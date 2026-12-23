use crate::{
    decode_base64_image, execute_request, validate_settings, EnvironmentContext, RunMetadata, RunOptions, Settings,
};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::convert::Infallible;
use std::net::SocketAddr;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{body::{Body, Bytes, Incoming}, header, service::service_fn, Method, Request, Response};
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::{net::TcpListener, sync::Semaphore};
use std::net::ToSocketAddrs;
use std::sync::Arc;
use std::time::Duration;


const MAX_BODY_BYTES: usize = 20_000_000;
const MAX_INFLIGHT_REQUESTS: usize = 16;
const MAX_CONNECTIONS: usize = 32;
const HEADER_TIMEOUT: Duration = Duration::from_secs(10);
const BODY_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Serialize, Deserialize)]
struct RemoteRequest {
    question: String,
    backend: Option<String>,
    model: Option<String>,
    response: Option<String>,
    turns: Option<String>,
    session: Option<String>,
    max_sentences: Option<usize>,
    timeout: Option<u64>,
    web: Option<bool>,
    netrc_machine: Option<String>,
    endpoint: Option<String>,
    image_b64: Option<String>,
    image_mime: Option<String>,
    environment: Option<EnvironmentContext>,
    os_environment_prompt: Option<String>,
    sticky_prompt: Option<String>,
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

type HttpResponse = Response<Full<Bytes>>;

fn json_response(status: u16, val: &Value) -> HttpResponse {
    Response::builder().status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Full::new(Bytes::from(serde_json::to_vec(val).unwrap_or_else(|_| b"{}".to_vec()))))
        .expect("valid HTTP response")
}

pub fn call_remote_server(
    url: &str,
    token: Option<&str>,
    opts: &RunOptions,
    overrides: &HashSet<String>,
) -> Result<(String, RunMetadata, String), String> {
    if opts.endpoint.is_some() {
        return Err("Remote requests use server-approved API profiles; --endpoint is available in standalone mode or on the server itself".into());
    }
    let parsed_url = url::Url::parse(url).map_err(|_| "invalid gateway URL")?;
    if !matches!(parsed_url.scheme(), "http" | "https") || parsed_url.host_str().is_none()
        || !parsed_url.username().is_empty() || parsed_url.password().is_some()
        || parsed_url.query().is_some() || parsed_url.fragment().is_some() {
        return Err("gateway URL must use HTTP(S) without embedded credentials, query or fragment".into());
    }
    let endpoint = format!("{}/ask", url.trim_end_matches('/'));
    let (image_b64, image_mime) = match &opts.image {
        Some(img) => (
            Some(base64::engine::general_purpose::STANDARD.encode(&img.bytes)),
            Some(img.mime.clone()),
        ),
        None => (None, None),
    };
    let payload = RemoteRequest {
        question: opts.question.clone(),
        backend: overrides.contains("backend").then(|| opts.settings.backend.clone()),
        model: opts.settings.model.clone().filter(|_| overrides.contains("model")),
        response: overrides.contains("response").then(|| opts.settings.response.clone()),
        turns: overrides.contains("turns").then(|| opts.settings.turns.clone()),
        session: opts.settings.session.clone(),
        max_sentences: overrides.contains("max_sentences").then_some(opts.settings.max_sentences),
        timeout: overrides.contains("timeout").then_some(opts.settings.timeout),
        web: overrides.contains("web").then_some(opts.settings.web),
        netrc_machine: overrides.contains("netrc_machine").then(|| opts.netrc_machine.clone()),
        endpoint: None,
        image_b64,
        image_mime,
        environment: Some(opts.environment.clone()),
        os_environment_prompt: (!opts.settings.os_environment_prompt.is_empty()).then(|| opts.settings.os_environment_prompt.clone()),
        sticky_prompt: (!opts.settings.sticky_prompt.is_empty()).then(|| opts.settings.sticky_prompt.clone()),
    };

    let agent = ureq::AgentBuilder::new().redirects(0).timeout_connect(Duration::from_secs(10)).build();
    let mut req = agent.post(&endpoint)
        .timeout(Duration::from_secs(payload.timeout.unwrap_or(86_400) + 10))
        .set("User-Agent", "askai-client/0.2");
    if let Some(tok) = token {
        req = req.set("Authorization", &format!("Bearer {tok}"));
    }

    let data: Value = match req.send_json(&payload) {
        Ok(r) => crate::read_json_response(r).map_err(|e| format!("invalid server JSON: {e}"))?,
        Err(ureq::Error::Status(code, r)) => {
            let body = r.into_string().unwrap_or_default();
            return Err(format!("Server HTTP {code}: {}", body.chars().take(400).collect::<String>()));
        }
        Err(e) => return Err(format!("Cannot reach askai server {endpoint}: {e}")),
    };

    if let Some(err) = data.get("error").and_then(Value::as_str) {
        return Err(err.to_string());
    }
    let answer = data
        .get("answer")
        .and_then(Value::as_str)
        .ok_or_else(|| "Server response missing answer".to_string())?
        .to_string();
    let meta: RunMetadata = data
        .get("metadata")
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or(RunMetadata {
            model: opts.settings.model.clone(),
            model_source: Some("remote".into()),
            usage: Default::default(),
            context_tokens: None,
        });
    let backend = data.get("backend").and_then(Value::as_str)
        .unwrap_or(&opts.settings.backend).to_string();
    Ok((answer, meta, backend))
}

pub fn serve_http(
    host: &str,
    port: u16,
    token: Option<&str>,
    base_settings: Settings,
    default_netrc: String,
    default_endpoint: Option<String>,
    allow_insecure_lan: bool,
) -> Result<(), String> {
    if token.is_some_and(|value| value.trim().is_empty()) {
        return Err("Server bearer token must not be empty".into());
    }
    let addr = (host.trim_matches(['[', ']']), port).to_socket_addrs()
        .map_err(|e| format!("invalid bind address: {e}"))?
        .next().ok_or("bind address did not resolve")?;
    if !addr.ip().is_loopback() {
        if token.is_none() {
            return Err("Non-loopback server requires --token or ASKAI_TOKEN".into());
        }
        if !allow_insecure_lan {
            return Err("Direct LAN HTTP requires --allow-insecure-lan; use loopback with SSH or an HTTPS proxy for encrypted access".into());
        }
        eprintln!("askai: Direct LAN HTTP is unencrypted; use only on a trusted network.");
    }
    let state = Arc::new(Gateway {
        token: token.map(String::from),
        base: base_settings,
        default_netrc,
        default_endpoint,
        requests: Arc::new(Semaphore::new(MAX_INFLIGHT_REQUESTS)),
    });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all().max_blocking_threads(MAX_INFLIGHT_REQUESTS).build()
        .map_err(|e| format!("cannot start gateway: {e}"))?;
    runtime.block_on(serve_connections(addr, state))
}

struct Gateway {
    token: Option<String>,
    base: Settings,
    default_netrc: String,
    default_endpoint: Option<String>,
    requests: Arc<Semaphore>,
}

async fn serve_connections(addr: SocketAddr, state: Arc<Gateway>) -> Result<(), String> {
    let listener = TcpListener::bind(addr).await.map_err(|e| format!("failed to bind {addr}: {e}"))?;
    eprintln!("askai: serving on http://{addr} (default={}/{})",
        state.base.backend, state.base.model.as_deref().unwrap_or("default"));
    let connections = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    loop {
        let (stream, _) = listener.accept().await.map_err(|e| format!("accept failed: {e}"))?;
        let Ok(connection_slot) = connections.clone().try_acquire_owned() else { continue; };
        let gateway = state.clone();
        tokio::spawn(async move {
            let _connection_slot = connection_slot;
            let deadline = HEADER_TIMEOUT + BODY_TIMEOUT + Duration::from_secs(gateway.base.timeout + 30);
            let connection = hyper::server::conn::http1::Builder::new()
                .timer(TokioTimer::new()).header_read_timeout(HEADER_TIMEOUT)
                .max_buf_size(32 * 1024).keep_alive(false)
                .serve_connection(TokioIo::new(stream), service_fn(move |req| {
                    let gateway = gateway.clone();
                    async move { Ok::<_, Infallible>(handle_request(req, gateway).await) }
                }));
            let _ = tokio::time::timeout(deadline, connection).await;
        });
    }
}

async fn handle_request(req: Request<Incoming>, gateway: Arc<Gateway>) -> HttpResponse {
    if req.method() == Method::GET && req.uri().path_and_query().is_some_and(|p| p.as_str() == "/health") {
        return json_response(200, &json!({"ok": true}));
    }
    if req.method() != Method::POST || req.uri().path_and_query().is_none_or(|p| p.as_str() != "/ask") {
        return json_response(404, &json!({"error": "not found"}));
    }
    if let Some(expected) = &gateway.token {
        let expected = format!("Bearer {expected}");
        let authorized = req.headers().get(header::AUTHORIZATION)
            .is_some_and(|value| ct_eq(value.as_bytes(), expected.as_bytes()));
        if !authorized { return json_response(401, &json!({"error": "unauthorized"})); }
    }
    let Ok(slot) = gateway.requests.clone().try_acquire_owned() else {
        return json_response(503, &json!({"error": "server busy; retry shortly"}));
    };
    if req.body().size_hint().upper().is_some_and(|n| n > MAX_BODY_BYTES as u64) {
        return json_response(400, &json!({"error": "body exceeds 20 MB limit"}));
    }
    let body = match tokio::time::timeout(BODY_TIMEOUT, Limited::new(req.into_body(), MAX_BODY_BYTES).collect()).await {
        Ok(Ok(body)) => body.to_bytes(),
        Ok(Err(_)) => return json_response(400, &json!({"error": "invalid request body or body exceeds 20 MB"})),
        Err(_) => return json_response(408, &json!({"error": "request body timed out"})),
    };
    let parsed: RemoteRequest = match serde_json::from_slice(&body) {
        Ok(value) => value,
        Err(_) => return json_response(400, &json!({"error": "invalid JSON request"})),
    };
    match tokio::task::spawn_blocking(move || {
        let _slot = slot;
        execute_remote(parsed, &gateway)
    }).await {
        Ok(response) => response,
        Err(_) => json_response(500, &json!({"error": "gateway request failed"})),
    }
}

fn execute_remote(parsed: RemoteRequest, gateway: &Gateway) -> HttpResponse {
    if parsed.endpoint.is_some() {
        return json_response(403, &json!({"error": "remote endpoint overrides are prohibited; use a server-approved API profile"}));
    }
    let question = parsed.question.trim().to_string();
    if question.is_empty() { return json_response(400, &json!({"error": "question must not be empty"})); }
    let base = &gateway.base;
    let mut s = base.clone();
    if let Some(backend) = parsed.backend {
        s.select_backend(&backend);
    }
    if let Some(model) = parsed.model { s.model = Some(model); }
    if let Some(value) = parsed.response { s.response = value; }
    if let Some(value) = parsed.turns { s.turns = value; }
    if let Some(value) = parsed.session { s.session = Some(value); }
    if let Some(value) = parsed.max_sentences { s.max_sentences = value; }
    if let Some(value) = parsed.timeout {
        if value > base.timeout {
            return json_response(400, &json!({"error": "request timeout exceeds server limit"}));
        }
        s.timeout = value;
    }
    if let Some(value) = parsed.web { s.web = value; }
    if let Some(value) = parsed.os_environment_prompt { s.os_environment_prompt = value; }
    if let Some(value) = parsed.sticky_prompt { s.sticky_prompt = value; }
    s.file_access = "none".into();
    if let Err(e) = validate_settings(&s) { return json_response(400, &json!({"error": e})); }
    let backend = match crate::backends::resolve_backend_name(&s.backend) {
        Ok(value) => value,
        Err(_) => return json_response(503, &json!({"error": "provider CLI is missing on server"})),
    };
    if s.backend == "auto" {
        if s.model.is_none() { s.model = s.default_model_for(&backend); }
        s.backend = backend.clone();
    }
    if matches!(backend.as_str(), "agy" | "codex" | "claude")
        && (s.web || s.turns == "multiturn") && !base.server_allow_agent_tools {
        return json_response(403, &json!({"error": "remote provider CLI web and resumed agent modes require server --allow-remote-agent-tools"}));
    }
    let profile = parsed.netrc_machine.unwrap_or_else(|| gateway.default_netrc.clone());
    if profile.trim().is_empty() { return json_response(400, &json!({"error": "API profile must be non-empty"})); }
    if backend == "api" && profile != gateway.default_netrc && !base.server_api_profiles.contains(&profile) {
        return json_response(403, &json!({"error": "API profile is not approved by the server"}));
    }
    let endpoint = if (backend == "api" && profile == gateway.default_netrc && base.backend != "google")
        || (backend == "google" && base.backend == "google") {
        gateway.default_endpoint.clone()
    } else { None };
    let image = match parsed.image_b64 {
        Some(b64) => match decode_base64_image(&b64, parsed.image_mime.as_deref()) {
            Ok(value) => Some(value),
            Err(e) => return json_response(400, &json!({"error": e})),
        },
        None => None,
    };
    if backend == "api" && s.model.as_deref().is_none_or(|m| m.trim().is_empty()) {
        return json_response(400, &json!({"error": "api requires --model <model-id>"}));
    }
    let environment = parsed.environment.unwrap_or_else(|| EnvironmentContext::detect(&s));
    let opts = RunOptions {
        settings: s, environment, question, netrc_machine: profile, endpoint, remote_request: true, image,
    };
    match execute_request(&opts) {
        Ok((answer, metadata)) => json_response(200, &json!({"answer": answer, "metadata": metadata, "backend": backend})),
        Err(e) => {
            let (code, message) = if e.contains("CLI is missing") {
                (503, "provider CLI is missing on server")
            } else if e.contains("Time limit reached") {
                (504, "provider request timed out")
            } else if e.contains("requires --model") {
                (400, "provider requires a model")
            } else {
                (502, "provider request failed; check host configuration and diagnostics")
            };
            json_response(code, &json!({"error": message}))
        }
    }
}
