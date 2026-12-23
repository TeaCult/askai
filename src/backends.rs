use crate::{
    append_raw_log, append_raw_log_with_secrets, open_private_file, private_directory, state_dir, user_home_dir, RunMetadata, RunOptions, Settings, TokenUsage, MAX_RESPONSE_BYTES,
};
use base64::Engine;
use serde_json::{json, Value};
use std::env;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tempfile::TempDir;

const MAX_SESSION_BYTES: usize = 64_000_000;
const MAX_SESSION_MESSAGES: usize = 200;

const GOOGLE_OPENAI_URL: &str = "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions";

const CODEX_DISABLED_FEATURES: &[&str] = &[
    "shell_tool",
    "shell_snapshot",
    "apps",
    "plugins",
    "hooks",
    "view_image",
    "multi_agent",
    "multi_agent_v2",
    "browser_use",
    "computer_use",
    "image_generation",
    "skill_search",
    "skill_mcp_dependency_install",
    "memories",
    "sleep_tool",
    "default_mode_request_user_input",
    "tool_call_mcp_elicitation",
    "auth_elicitation",
    "request_permissions_tool",
    "goals",
];

pub fn resolve_model_alias(backend: &str, model: Option<&str>) -> Option<String> {
    let m = model?.trim();
    if m.is_empty() {
        return None;
    }
    let mapped = match (backend, m.to_ascii_lowercase().as_str()) {
        ("google", "helium") => "gemini-helium",
        ("google", "neon") => "gemini-4-neon",
        ("google", "flash") => "gemini-3.8-flash",
        ("google", "lite") => "gemini-3.5-flash-lite",
        (_, "helium") => "gemini-helium-medium",
        (_, "neon") => "gemini-4-neon-high",
        (_, "sol") => "gpt-6.2-sol",
        (_, "astra") => "gpt-6.3-astra",
        (_, "luna") => "gpt-6-luna",
        _ => m,
    };
    Some(mapped.to_string())
}

pub fn response_instructions(settings: &Settings) -> String {
    let file_tools = settings.file_access != "none";
    let command_target = if file_tools { "proposed commands" } else { "commands" };
    let mut instructions = match settings.response.as_str() {
        "code-only" => format!("You are askai in --code-only mode. Return ONLY the requested shell command or code with no prose, headings, Markdown, code fences, or explanations. If given an output schema, put the result in its answer field. Never ask questions or execute {command_target}."),
        "command" => format!("You are askai, a terminal assistant that returns exactly ONE bare single-line shell command with no prose, Markdown, or code fences. If given an output schema, put that command in its command field. Never execute {command_target}."),
        "one-line" => "You are askai, a concise terminal assistant. Return exactly one line: a bare command when applicable, otherwise a concise answer. No Markdown or code fences. If given an output schema, put the final answer in its answer field.".to_string(),
        "auto" => format!(
            "You are askai, a concise terminal assistant. When a shell command answers the request, return one bare single-line command; otherwise give a concise complete answer in at most {} sentences. No Markdown or code fences. If given an output schema, put the result in its answer field. Never execute {command_target}.",
            settings.max_sentences
        ),
        _ => format!(
            "You are askai, a concise terminal assistant. Give a concise, precise, and complete explanation in at most {} sentences (unless the user's request explicitly asks for a different length or format). No headings, lists, Markdown, or code fences. If given an output schema, put the final answer in its answer field. Never execute {command_target}.",
            settings.max_sentences
        ),
    };
    if file_tools {
        // Explicit file mode permits inspection, including Codex's read-only shell tool.
        instructions.push_str(" File inspection is enabled. Use the available read-only tools to inspect the requested files. Never modify files or run the commands you recommend.");
    }
    instructions
}

fn filesystem_root() -> PathBuf {
    env::current_dir().ok().and_then(|cwd| cwd.ancestors().last().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from(std::path::MAIN_SEPARATOR.to_string()))
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    #[allow(unused_mut)]
    let mut candidates = vec![name.to_string()];
    #[cfg(windows)]
    {
        for ext in [".exe", ".cmd", ".bat"] {
            candidates.push(format!("{name}{ext}"));
        }
    }
    for dir in env::split_paths(&path_var) {
        for cand in &candidates {
            let full = dir.join(cand);
            if full.is_file() {
                return Some(full);
            }
        }
    }
    None
}

pub fn resolve_backend_name(requested: &str) -> Result<String, String> {
    if requested != "auto" {
        return Ok(requested.to_string());
    }
    for name in ["agy", "codex", "claude"] {
        if find_in_path(name).is_some() {
            return Ok(name.to_string());
        }
    }
    Err("no supported AI CLI found on PATH (agy, codex, claude)".into())
}

pub(crate) struct CmdOutput {
    pub(crate) code: i32,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
}

pub(crate) struct ProviderProcess {
    pub child: Child,
    #[cfg(windows)]
    job: Option<WindowsJob>,
}

#[cfg(windows)]
struct WindowsJob(windows_sys::Win32::Foundation::HANDLE);
#[cfg(windows)]
impl Drop for WindowsJob {
    fn drop(&mut self) {
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0); }
    }
}

impl ProviderProcess {
    pub(crate) fn spawn(mut command: Command) -> std::io::Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let child = command.spawn()?;
        #[cfg(windows)]
        let job = {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::System::JobObjects::*;
            unsafe {
                let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if handle.is_null() { None } else {
                    let job = WindowsJob(handle);
                    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                    let configured = SetInformationJobObject(handle, JobObjectExtendedLimitInformation,
                        &limits as *const _ as *const _, std::mem::size_of_val(&limits) as u32);
                    if configured != 0 && AssignProcessToJobObject(handle, child.as_raw_handle() as _) != 0 {
                        Some(job)
                    } else { None }
                }
            }
        };
        Ok(Self { child, #[cfg(windows)] job })
    }

    pub(crate) fn terminate(&mut self) {
        #[cfg(unix)]
        unsafe {
            // The child starts its own process group. Terminate descendants even if the leader exited.
            libc::kill(-(self.child.id() as libc::pid_t), libc::SIGKILL);
        }
        #[cfg(windows)]
        {
            if let Some(job) = self.job.take() {
                drop(job);
            } else if self.child.try_wait().ok().flatten().is_none() {
                // A restrictive parent job can reject nested jobs. Fall back to the built-in tree terminator.
                let _ = Command::new("taskkill").args(["/PID", &self.child.id().to_string(), "/T", "/F"])
                    .stdout(Stdio::null()).stderr(Stdio::null()).status();
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for ProviderProcess {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            self.terminate();
        }
    }
}

fn read_subprocess_output(mut pipe: impl Read + Send + 'static) -> mpsc::Receiver<Result<String, String>> {
    let (tx, rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut data = Vec::new();
        let result = pipe.by_ref().take((MAX_RESPONSE_BYTES + 1) as u64).read_to_end(&mut data)
            .map_err(|e| format!("subprocess output read failed: {e}"))
            .and_then(|_| {
                if data.len() > MAX_RESPONSE_BYTES { Err("subprocess output exceeds 16 MB limit".into()) }
                else { Ok(String::from_utf8_lossy(&data).into_owned()) }
            });
        let _ = tx.send(result);
    });
    rx
}

pub(crate) fn run_command_with_timeout(
    mut cmd: Command,
    stdin_data: Option<&str>,
    timeout: Duration,
) -> Result<CmdOutput, String> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd.stdin(if stdin_data.is_some() { Stdio::piped() } else { Stdio::null() });
    let mut process = ProviderProcess::spawn(cmd).map_err(|e| format!("failed to launch subprocess: {e}"))?;
    if let (Some(input), Some(mut stdin)) = (stdin_data, process.child.stdin.take()) {
        let owned = input.as_bytes().to_vec();
        thread::spawn(move || { let _ = stdin.write_all(&owned); });
    }
    let out = read_subprocess_output(process.child.stdout.take().unwrap());
    let err = read_subprocess_output(process.child.stderr.take().unwrap());
    let deadline = Instant::now() + timeout;
    let status = loop {
        match process.child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(25)),
            Ok(None) => {
                process.terminate();
                return Err("Time limit reached; no answer was returned.".into());
            }
            Err(e) => return Err(format!("wait error: {e}")),
        }
    };
    let receive = |rx: mpsc::Receiver<Result<String, String>>| {
        rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| "Time limit reached reading subprocess output.".to_string())?
    };
    let output = receive(out).and_then(|stdout| receive(err).map(|stderr| (stdout, stderr)));
    match output {
        Ok((stdout, stderr)) => Ok(CmdOutput { code: status.code().unwrap_or(1), stdout, stderr }),
        Err(e) => { process.terminate(); Err(e) }
    }
}

fn unix_timestamp_str() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{secs}")
}

fn build_platform_prompt(opts: &RunOptions, include_instructions: bool, image_path: Option<&Path>) -> String {
    let ctx = json!({
        "os": opts.environment.os,
        "arch": opts.environment.arch,
        "shell": opts.environment.shell,
        "distribution": opts.environment.distribution,
        "web_search_enabled": opts.settings.web,
        "file_access": opts.settings.file_access,
    });
    let mut out = String::new();
    if include_instructions {
        out.push_str(&response_instructions(&opts.settings));
        out.push_str("\n\n");
    }
    if let Some(p) = image_path {
        out.push_str(&format!("Inspect the attached screenshot file at: {}\n\n", p.display()));
    }
    out.push_str(&format!("Platform context: {}\n", ctx));
    if !opts.settings.os_environment_prompt.trim().is_empty() {
        out.push_str(&format!("OS and environment information: {}\n", opts.settings.os_environment_prompt.trim()));
    }
    if !opts.settings.sticky_prompt.trim().is_empty() {
        out.push_str(&format!("Additional instructions: {}\n", opts.settings.sticky_prompt.trim()));
    }
    out.push_str(&format!("\nRequest:\n{}\n", opts.question));
    out
}

fn write_temp_image(dir: &Path, opts: &RunOptions) -> Result<Option<PathBuf>, String> {
    let Some(ref img) = opts.image else { return Ok(None) };
    let ext = match img.mime.as_str() {
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        _ => "png",
    };
    let path = dir.join(format!("screenshot.{ext}"));
    fs::write(&path, &img.bytes).map_err(|e| format!("failed writing temp image: {e}"))?;
    Ok(Some(path))
}

fn is_plain_one_turn(opts: &RunOptions) -> bool {
    opts.settings.turns == "oneturn"
        && !opts.settings.web
        && opts.settings.file_access == "none"
        && opts.image.is_none()
}

fn write_agy_lean_agent(home: &Path, settings: &Settings) -> Result<(), String> {
    let agents_dir = home.join(".agents").join("agents");
    fs::create_dir_all(&agents_dir)
        .map_err(|e| format!("failed creating agy agents directory: {e}"))?;
    fs::write(
        agents_dir.join("askai-lean.md"),
        format!(
            "---\nname: askai-lean\ndescription: Answer focused questions\nmainAgent: true\nsubagent: false\nexcludeDefaultComponents: true\ntools: []\ncommandExecutionPolicy: off\n---\n{}\n",
            response_instructions(settings)
        ),
    )
    .map_err(|e| format!("failed writing agy agent: {e}"))
}

// ACP exchanges newline-delimited JSON-RPC over the official agy subprocess.
// Pipe I/O runs on threads so the deadline also covers a stalled writer.
struct AcpProcess {
    process: ProviderProcess,
    requests: mpsc::Sender<Value>,
    responses: mpsc::Receiver<Result<Value, String>>,
}

impl AcpProcess {
    fn start(mut cmd: Command) -> Result<Self, String> {
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut process = ProviderProcess::spawn(cmd).map_err(|e| format!("failed to launch agy ACP: {e}"))?;
        let mut stdin = process.child.stdin.take().unwrap();
        let stdout = process.child.stdout.take().unwrap();
        let mut stderr = process.child.stderr.take().unwrap();
        let (requests, incoming) = mpsc::channel::<Value>();
        let (outgoing, responses) = mpsc::sync_channel(32);
        let errors = outgoing.clone();
        thread::spawn(move || {
            for msg in incoming {
                if serde_json::to_writer(&mut stdin, &msg).is_err() || stdin.write_all(b"\n").is_err() || stdin.flush().is_err() {
                    let _ = errors.send(Err("failed writing to agy ACP".into()));
                    break;
                }
            }
        });
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut line = Vec::new();
                let result = reader.by_ref().take((MAX_RESPONSE_BYTES + 1) as u64).read_until(b'\n', &mut line);
                let msg = match result {
                    Ok(0) => break,
                    Ok(n) if n <= MAX_RESPONSE_BYTES => serde_json::from_slice(&line).map_err(|e| e.to_string()),
                    Ok(_) => Err("ACP response exceeds 16 MB limit".into()),
                    Err(e) => Err(e.to_string()),
                };
                let failed = msg.is_err();
                if outgoing.send(msg).is_err() || failed { return; }
            }
            let _ = outgoing.send(Err("agy ACP exited before returning a response".into()));
        });
        thread::spawn(move || { let _ = std::io::copy(&mut stderr, &mut std::io::sink()); });
        Ok(Self { process, requests, responses })
    }

    fn request(
        &self, id: u64, method: &str, params: Value, deadline: Instant,
        mut on_update: impl FnMut(&Value),
    ) -> Result<Value, String> {
        self.requests.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .map_err(|_| "agy ACP input closed".to_string())?;
        loop {
            let left = deadline.checked_duration_since(Instant::now())
                .ok_or_else(|| "Time limit reached; no answer was returned.".to_string())?;
            let msg = self.responses.recv_timeout(left).map_err(|e| match e {
                mpsc::RecvTimeoutError::Timeout => "Time limit reached; no answer was returned.".to_string(),
                mpsc::RecvTimeoutError::Disconnected => "agy ACP exited before returning a response".to_string(),
            })??;
            if msg.get("id").and_then(Value::as_u64) == Some(id) && msg.get("method").is_none() {
                if let Some(err) = msg.get("error") {
                    return Err(format!("agy ACP {method}: {err}"));
                }
                return msg.get("result").cloned().ok_or_else(|| format!("agy ACP {method} returned no result"));
            }
            if let Some(request_id) = msg.get("id") {
                // An image-only agent has no authorized tools or interactive prompts.
                self.requests.send(json!({"jsonrpc":"2.0","id":request_id,"error":{"code":-32601,"message":"Unsupported client request"}}))
                    .map_err(|_| "agy ACP input closed".to_string())?;
            } else if msg.get("method").and_then(Value::as_str) == Some("session/update") {
                if let Some(update) = msg.pointer("/params/update") { on_update(update); }
            }
        }
    }
}

impl Drop for AcpProcess {
    fn drop(&mut self) {
        self.process.terminate();
    }
}

fn run_agy_image(opts: &RunOptions, timeout: Duration, started: Instant) -> Result<(String, RunMetadata), String> {
    let bin = find_in_path("agy").ok_or_else(|| "agy CLI is missing".to_string())?;
    let tmp = TempDir::new().map_err(|e| format!("tempdir error: {e}"))?;
    write_agy_lean_agent(tmp.path(), &opts.settings)?;
    let mut cmd = Command::new(bin);
    cmd.args(["acp", "--agent", "askai-lean", "--include-default-customizations=false"])
        .env("HOME", tmp.path()).env("USERPROFILE", tmp.path()).current_dir(tmp.path());
    let acp = AcpProcess::start(cmd)?;
    let deadline = started + timeout;
    let init = acp.request(1, "initialize", json!({
        "protocolVersion":1, "clientCapabilities":{}, "clientInfo":{"name":"askai","version":"0.2"}
    }), deadline, |_| {})?;
    if init.pointer("/agentCapabilities/promptCapabilities/image").and_then(Value::as_bool) != Some(true) {
        return Err("This agy ACP version does not support image attachments".into());
    }
    let session = acp.request(2, "session/new", json!({"cwd":tmp.path(),"mcpServers":[]}), deadline, |_| {})?;
    let sid = session.get("sessionId").and_then(Value::as_str).ok_or("agy ACP returned no session ID")?;
    let model = resolve_model_alias("agy", opts.settings.model.as_deref())
        .or_else(|| session.pointer("/models/currentModelId").and_then(Value::as_str).map(str::to_string));
    if let Some(m) = &model {
        acp.request(3, "session/set_model", json!({"sessionId":sid,"modelId":m}), deadline, |_| {})?;
    }
    let prompt = build_platform_prompt(opts, false, None);
    let image = opts.image.as_ref().ok_or("agy ACP requires an image")?;
    let mut answer = String::new();
    let mut oversized = false;
    let result = acp.request(4, "session/prompt", json!({"sessionId":sid,"prompt":[
        {"type":"text","text":prompt},
        {"type":"image","mimeType":image.mime,"data":base64::engine::general_purpose::STANDARD.encode(&image.bytes)}
    ]}), deadline, |update| {
        if update.get("sessionUpdate").and_then(Value::as_str) == Some("agent_message_chunk") {
            if let Some(text) = update.pointer("/content/text").and_then(Value::as_str) {
                if answer.len() + text.len() <= MAX_RESPONSE_BYTES && !oversized {
                    answer.push_str(text);
                } else { oversized = true; }
            }
        }
    })?;
    if oversized { return Err("ACP answer exceeds 16 MB limit".into()); }
    let u = result.get("usage");
    let usage = TokenUsage {
        input_tokens: u.and_then(|v| v.get("inputTokens")).and_then(Value::as_u64),
        output_tokens: u.and_then(|v| v.get("outputTokens")).and_then(Value::as_u64),
        total_tokens: u.and_then(|v| v.get("totalTokens")).and_then(Value::as_u64),
        cache_read_tokens: u.and_then(|v| v.get("cachedReadTokens")).and_then(Value::as_u64),
    };
    let context_tokens = usage.input_tokens.map(|n| n + usage.cache_read_tokens.unwrap_or(0));
    append_raw_log(opts.settings.raw_log.as_deref(), &json!({
        "ts":unix_timestamp_str(), "backend":"agy", "transport":"acp", "model":model,
        "duration_seconds":started.elapsed().as_secs_f64(), "prompt":prompt,
        "response":answer, "usage":usage, "context_tokens":context_tokens,
    }));
    if result.get("stopReason").and_then(Value::as_str) != Some("end_turn") || answer.trim().is_empty() {
        return Err(format!("agy ACP did not complete the image response: {}", result.get("stopReason").unwrap_or(&Value::Null)));
    }
    Ok((answer, RunMetadata {
        model, model_source: Some("selected".into()), usage, context_tokens,
    }))
}

fn run_agy(opts: &RunOptions, timeout: Duration, started: Instant) -> Result<(String, RunMetadata), String> {
    if opts.settings.turns == "oneturn" && !opts.settings.web && opts.settings.file_access == "none" && opts.image.is_some() {
        return run_agy_image(opts, timeout, started);
    }
    let bin = find_in_path("agy").ok_or_else(|| "agy CLI is missing".to_string())?;
    let tmp = TempDir::new().map_err(|e| format!("tempdir error: {e}"))?;
    let img_path = write_temp_image(tmp.path(), opts)?;
    let lean = is_plain_one_turn(opts);
    let prompt = build_platform_prompt(opts, !lean, img_path.as_deref());
    let model = resolve_model_alias("agy", opts.settings.model.as_deref());

    // Omit --json-schema to avoid agy's extra 2nd schema-formatting LLM turn (~2.5k tokens saved).
    let mut cmd = Command::new(bin);
    cmd.args([
        "--print",
        &prompt,
        "--output-format",
        "stream-json",
        "--disable-slash-commands",
        "--print-timeout",
        &format!("{}s", opts.settings.timeout),
    ]);
    if !lean {
        cmd.args(["--mode", "plan", "--sandbox"]);
    }
    if opts.settings.turns == "multiturn" {
        if let Some(ref sid) = opts.settings.session {
            cmd.args(["--conversation", sid]);
        } else {
            cmd.arg("--continue");
        }
    }
    if let Some(ref m) = model {
        cmd.args(["--model", m]);
    }
    if opts.settings.file_access == "cwd" {
        if let Ok(cwd) = env::current_dir() {
            cmd.args(["--add-dir", &cwd.to_string_lossy()]);
        }
    } else if opts.settings.file_access == "all" {
        cmd.args(["--add-dir", &filesystem_root().to_string_lossy()]);
    }
    if let Some(ref ip) = img_path {
        if let Some(parent) = ip.parent() {
            cmd.args(["--add-dir", &parent.to_string_lossy()]);
        }
    }
    if opts.settings.turns == "oneturn" {
        let clean_home = tmp.path().join("agy-home");
        fs::create_dir_all(&clean_home).map_err(|e| format!("failed creating agy-home: {e}"))?;
        if lean {
            write_agy_lean_agent(&clean_home, &opts.settings)?;
            cmd.args(["--agent", "askai-lean"]);
        }
        cmd.env("HOME", &clean_home);
        cmd.env("USERPROFILE", &clean_home);
        cmd.current_dir(&clean_home);
    }

    let res = run_command_with_timeout(cmd, None, timeout)?;
    append_raw_log(
        opts.settings.raw_log.as_deref(),
        &json!({
            "ts": unix_timestamp_str(),
            "backend": "agy",
            "model": model,
            "turns": opts.settings.turns,
            "returncode": res.code,
            "duration_seconds": (started.elapsed().as_secs_f64() * 1000.0).round() / 1000.0,
            "prompt": prompt,
            "stdout": res.stdout,
            "stderr": res.stderr,
        }),
    );
    if res.code != 0 {
        let tail = res.stderr.lines().rev().take(8).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
        return Err(format!("agy exited {}: {tail}", res.code));
    }

    let mut final_obj: Option<Value> = None;
    let mut last_ctx: Option<u64> = None;
    for line in res.stdout.lines() {
        let Ok(ev) = serde_json::from_str::<Value>(line) else { continue };
        match ev.get("event").and_then(Value::as_str) {
            Some("step_update") => {
                if let Some(step) = ev.get("step_update") {
                    if step.get("step_type").and_then(Value::as_str) == Some("agent_response")
                        && step.get("state").and_then(Value::as_str) == Some("DONE")
                    {
                        if let Some(inp) = step.get("usage").and_then(|u| u.get("input_tokens")).and_then(Value::as_u64) {
                            let cache = step.pointer("/usage/cache_read_tokens").and_then(Value::as_u64).unwrap_or(0);
                            last_ctx = Some(inp + cache);
                        }
                    }
                }
            }
            Some("result") => final_obj = ev.get("result").cloned(),
            _ => {}
        }
    }
    let final_res = final_obj.ok_or_else(|| "agy did not return a terminal result".to_string())?;
    if final_res.get("status").and_then(Value::as_str) != Some("SUCCESS") {
        return Err(format!("agy returned non-success status: {}", final_res));
    }
    let text = final_res
        .get("response")
        .and_then(Value::as_str)
        .or_else(|| {
            final_res
                .get("structured_output")
                .and_then(|s| s.get("answer").or_else(|| s.get("command")))
                .and_then(Value::as_str)
        })
        .ok_or_else(|| "agy response missing text".to_string())?
        .to_string();
    let u = final_res.get("usage");
    let usage = TokenUsage {
        input_tokens: u.and_then(|x| x.get("input_tokens")).and_then(Value::as_u64),
        output_tokens: u.and_then(|x| x.get("output_tokens")).and_then(Value::as_u64),
        total_tokens: u.and_then(|x| x.get("total_tokens")).and_then(Value::as_u64),
        cache_read_tokens: u.and_then(|x| x.get("cache_read_tokens")).and_then(Value::as_u64),
    };
    Ok((
        text,
        RunMetadata {
            model,
            model_source: Some("selected".into()),
            usage,
            context_tokens: last_ctx,
        },
    ))
}

fn prepare_isolated_codex_home(dir: &Path) -> Result<PathBuf, String> {
    let isolated = dir.join("codex-home");
    private_directory(&isolated).map_err(|e| format!("failed creating codex-home: {e}"))?;
    let src_home = env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| user_home_dir().map(|h| h.join(".codex")));
    if let Some(src) = src_home {
        let auth = src.join("auth.json");
        if auth.exists() {
            let dst = isolated.join("auth.json");
            #[cfg(unix)]
            {
                let _ = std::os::unix::fs::symlink(&auth, &dst).or_else(|_| fs::copy(&auth, &dst).map(|_| ()));
            }
            #[cfg(not(unix))]
            {
                let _ = fs::copy(&auth, &dst);
            }
        }
    }
    Ok(isolated)
}

fn run_codex(opts: &RunOptions, timeout: Duration, started: Instant) -> Result<(String, RunMetadata), String> {
    let bin = find_in_path("codex").ok_or_else(|| "codex CLI is missing".to_string())?;
    let tmp = TempDir::new().map_err(|e| format!("tempdir error: {e}"))?;
    let img_path = write_temp_image(tmp.path(), opts)?;
    let answer_file = tmp.path().join("answer.txt");
    let prompt = build_platform_prompt(opts, false, None);
    let model = resolve_model_alias("codex", opts.settings.model.as_deref());
    let is_multi = opts.settings.turns == "multiturn";
    let lean = is_plain_one_turn(opts);

    let mut cmd = Command::new(bin);
    cmd.args(["--no-daemon", "--ask-for-approval", "never", "exec"]);
    if is_multi {
        cmd.arg("resume");
        if let Some(ref sid) = opts.settings.session {
            cmd.arg(sid);
        } else {
            cmd.arg("--last");
        }
    }
    cmd.args(["--ignore-user-config", "--ignore-rules"]);
    if !is_multi {
        cmd.arg("--ephemeral");
    }
    let work_dir = if opts.settings.file_access == "cwd" {
        env::current_dir().unwrap_or_else(|_| tmp.path().to_path_buf())
    } else if opts.settings.file_access == "all" {
        filesystem_root()
    } else {
        tmp.path().to_path_buf()
    };
    cmd.args([
        "--json",
        "--skip-git-repo-check",
        "--sandbox",
        "read-only",
        "--color",
        "never",
        "--cd",
        &work_dir.to_string_lossy(),
        "-c",
        "project_doc_max_bytes=0",
        "-c",
        "skills.include_instructions=false",
        "-c",
        "skills.bundled.enabled=false",
        "-c",
        &format!(
            "developer_instructions={}",
            serde_json::to_string(&response_instructions(&opts.settings)).unwrap()
        ),
        "-c",
        if opts.settings.web { "web_search=\"live\"" } else { "web_search=\"disabled\"" },
    ]);
    for feat in CODEX_DISABLED_FEATURES {
        if opts.settings.file_access != "none" && *feat == "shell_tool" {
            cmd.args(["--enable", feat]);
            continue;
        }
        cmd.args(["--disable", feat]);
    }
    if lean {
        let instructions = tmp.path().join("model-instructions.md");
        fs::write(&instructions, response_instructions(&opts.settings))
            .map_err(|e| format!("failed writing Codex model instructions: {e}"))?;
        cmd.args([
            "--no-subagents",
            "-c",
            &format!(
                "model_instructions_file={}",
                serde_json::to_string(&instructions.to_string_lossy()).unwrap()
            ),
        ]);
    }
    if let Some(ref m) = model {
        cmd.args(["--model", m]);
    }
    if let Some(ref ip) = img_path {
        cmd.args(["--image", &ip.to_string_lossy()]);
    }
    cmd.args(["--output-last-message", &answer_file.to_string_lossy(), "-"]);

    if !is_multi {
        let codex_home = prepare_isolated_codex_home(tmp.path())?;
        cmd.env("CODEX_HOME", codex_home);

    }

    let res = run_command_with_timeout(cmd, Some(&prompt), timeout)?;
    append_raw_log(
        opts.settings.raw_log.as_deref(),
        &json!({
            "ts": unix_timestamp_str(),
            "backend": "codex",
            "model": model,
            "turns": opts.settings.turns,
            "returncode": res.code,
            "duration_seconds": (started.elapsed().as_secs_f64() * 1000.0).round() / 1000.0,
            "prompt": prompt,
            "stdout": res.stdout,
            "stderr": res.stderr,
        }),
    );
    if res.code != 0 {
        let tail = res.stderr.lines().rev().take(8).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
        return Err(format!("codex exited {}: {tail}", res.code));
    }
    let mut answer = String::new();
    File::open(&answer_file).and_then(|file| file.take((MAX_RESPONSE_BYTES + 1) as u64).read_to_string(&mut answer))
        .map_err(|_| "codex returned no valid final answer".to_string())?;
    if answer.len() > MAX_RESPONSE_BYTES { return Err("codex answer exceeds 16 MB limit".into()); }
    let answer = answer.trim().to_string();
    let mut usage = TokenUsage::default();
    for line in res.stdout.lines() {
        let Ok(ev) = serde_json::from_str::<Value>(line) else { continue };
        if ev.get("type").and_then(Value::as_str) == Some("turn.completed") {
            if let Some(u) = ev.get("usage") {
                usage.input_tokens = u.get("input_tokens").and_then(Value::as_u64);
                usage.output_tokens = u.get("output_tokens").and_then(Value::as_u64);
                usage.cache_read_tokens = u.get("cached_input_tokens").and_then(Value::as_u64);
            }
        }
    }
    Ok((
        answer,
        RunMetadata {
            model,
            model_source: Some("selected".into()),
            usage,
            context_tokens: None,
        },
    ))
}

fn run_claude(opts: &RunOptions, timeout: Duration, started: Instant) -> Result<(String, RunMetadata), String> {
    let bin = find_in_path("claude").ok_or_else(|| "claude CLI is missing".to_string())?;
    let tmp = TempDir::new().map_err(|e| format!("tempdir error: {e}"))?;
    let img_path = write_temp_image(tmp.path(), opts)?;
    let prompt = build_platform_prompt(opts, true, img_path.as_deref());
    let model = resolve_model_alias("claude", opts.settings.model.as_deref());

    let mut cmd = Command::new(bin);
    cmd.args(["-p", &prompt, "--output-format", "json", "--setting-sources", "",
        "--strict-mcp-config", "--mcp-config", r#"{"mcpServers":{}}"#]);
    if opts.settings.turns == "oneturn" {
        cmd.arg("--no-session-persistence");
        cmd.current_dir(tmp.path());
    } else if let Some(ref sid) = opts.settings.session {
        cmd.args(["--resume", sid]);
    } else {
        cmd.arg("--continue");
    }
    if opts.settings.file_access != "none" {
        let tools = if opts.settings.web { "Read,Glob,Grep,WebSearch,WebFetch" } else { "Read,Glob,Grep" };
        cmd.args(["--tools", tools]);
        let dir = if opts.settings.file_access == "all" {
            filesystem_root()
        } else {
            env::current_dir().unwrap_or_else(|_| tmp.path().to_path_buf())
        };
        cmd.args(["--add-dir", &dir.to_string_lossy()]);
        if let Some(ref ip) = img_path {
            cmd.args(["--add-dir", &ip.parent().unwrap().to_string_lossy()]);
        }
    } else if let Some(ref ip) = img_path {
        cmd.args(["--tools", if opts.settings.web { "Read,WebSearch,WebFetch" } else { "Read" }]);
        cmd.args(["--add-dir", &ip.parent().unwrap().to_string_lossy()]);
        if opts.remote_request {
            // Restricted mode confines the provider file tools to the request directory.
            // Restrict read permission to the exact attachment even in an opted-in resumed session.
            let path = ip.to_string_lossy().replace('\\', "/");
            let rule = format!("Read(//{})", path.trim_start_matches('/'));
            let allowed = if opts.settings.web { format!("{rule},WebSearch,WebFetch") } else { rule };
            cmd.args(["--restricted", "--permission-mode", "dontAsk", "--allowedTools", &allowed]);
        }
    } else if opts.settings.web {
        cmd.args(["--tools", "WebSearch,WebFetch"]);
    } else {
        cmd.args(["--tools", ""]);
    }
    if let Some(ref m) = model {
        cmd.args(["--model", m]);
    }

    let res = run_command_with_timeout(cmd, None, timeout)?;
    append_raw_log(
        opts.settings.raw_log.as_deref(),
        &json!({
            "ts": unix_timestamp_str(),
            "backend": "claude",
            "model": model,
            "turns": opts.settings.turns,
            "returncode": res.code,
            "duration_seconds": (started.elapsed().as_secs_f64() * 1000.0).round() / 1000.0,
            "prompt": prompt,
            "stdout": res.stdout,
            "stderr": res.stderr,
        }),
    );
    if res.code != 0 {
        return Err(format!("claude exited {}: {}", res.code, res.stderr.trim()));
    }
    let payload: Value = serde_json::from_str(&res.stdout)
        .map_err(|_| "claude did not return valid JSON output".to_string())?;
    if payload.get("is_error").and_then(Value::as_bool) == Some(true) {
        return Err(payload.get("result").and_then(Value::as_str).unwrap_or("claude error").into());
    }
    let answer = payload
        .get("result")
        .and_then(Value::as_str)
        .ok_or_else(|| "claude JSON output missing result".to_string())?
        .trim()
        .to_string();
    let u = payload.get("usage");
    Ok((
        answer,
        RunMetadata {
            model: payload.get("model").and_then(Value::as_str).map(String::from).or(model),
            model_source: Some("runtime".into()),
            usage: TokenUsage {
                input_tokens: u.and_then(|x| x.get("input_tokens")).and_then(Value::as_u64),
                output_tokens: u.and_then(|x| x.get("output_tokens")).and_then(Value::as_u64),
                total_tokens: None,
                cache_read_tokens: u.and_then(|x| x.get("cache_read_input_tokens")).and_then(Value::as_u64),
            },
            context_tokens: None,
        },
    ))
}

fn netrc_path() -> Option<PathBuf> {
    let home = user_home_dir()?;
    #[cfg(windows)]
    {
        let p = home.join("_netrc");
        if p.exists() {
            return Some(p);
        }
    }
    let p = home.join(".netrc");
    if p.exists() { Some(p) } else { None }
}

/// Parse named netrc entries with quoting, escaping, comments, and macro skipping.
fn netrc_words(text: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut chars = text.chars().peekable();
    let mut expects_value = false;
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() { chars.next(); continue; }
        if c == '#' {
            for c in chars.by_ref() { if c == '\n' { break; } }
            continue;
        }
        let mut word = String::new();
        let mut quoted = false;
        while let Some(&next) = chars.peek() {
            if !quoted && next.is_whitespace() { break; }
            chars.next();
            match next {
                '\\' => word.push(chars.next().ok_or("invalid netrc escape")?),
                '"' => quoted = !quoted,
                _ => word.push(next),
            }
        }
        if quoted { return Err("unterminated netrc quoted value".into()); }
        if word == "macdef" && !expects_value {
            // Skip the macro name and its body, ending at the first blank line.
            for c in chars.by_ref() { if c == '\n' { break; } }
            let mut line_has_content = false;
            for c in chars.by_ref() {
                if c == '\n' {
                    if !line_has_content { break; }
                    line_has_content = false;
                } else if c != '\r' { line_has_content = true; }
            }
        } else {
            expects_value = !expects_value && matches!(word.as_str(), "machine" | "login" | "password" | "account");
            words.push(word);
        }
    }
    Ok(words)
}

type NetrcEntry = (Option<String>, Option<String>);

fn lookup_netrc(machine: &str) -> Result<Option<NetrcEntry>, String> {
    let Some(path) = netrc_path() else { return Ok(None); };
    let file = File::open(path).map_err(|e| format!("cannot open netrc: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let metadata = file.metadata().map_err(|e| format!("cannot inspect netrc: {e}"))?;
        if !metadata.is_file() || metadata.permissions().mode() & 0o077 != 0 {
            return Err("netrc must be a private regular file; run chmod 600 ~/.netrc".into());
        }
    }
    let mut contents = String::new();
    file.take(1_000_001).read_to_string(&mut contents)
        .map_err(|e| format!("cannot read netrc: {e}"))?;
    if contents.len() > 1_000_000 { return Err("netrc exceeds 1 MB limit".into()); }
    let words = netrc_words(&contents)?;
    let mut words = words.iter();
    let mut active = false;
    let mut login = None;
    let mut password = None;
    while let Some(token) = words.next() {
        match token.as_str() {
            "machine" => {
                if active { break; }
                active = words.next().is_some_and(|name| name == machine);
            }
            "default" => { if active { break; } }
            "login" => { let value = words.next(); if active { login = value.cloned(); } }
            "password" => { let value = words.next(); if active { password = value.cloned(); } }
            "account" => { words.next(); }
            _ => {}
        }
    }
    Ok(active.then_some((login, password)))
}

fn normalize_chat_url(url: &str) -> Result<String, String> {
    let mut url = url::Url::parse(url.trim()).map_err(|_| "Invalid API endpoint URL".to_string())?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none()
        || !url.username().is_empty() || url.password().is_some() {
        return Err("API endpoint must be an HTTP(S) URL without embedded credentials".into());
    }
    let path = url.path().trim_end_matches('/');
    if !path.ends_with("/chat/completions") {
        let path = format!("{path}/chat/completions");
        url.set_path(&path);
    }
    url.set_fragment(None);
    Ok(url.to_string())
}

fn loggable_endpoint(endpoint: &str) -> String {
    let Ok(mut url) = url::Url::parse(endpoint) else { return "[invalid URL]".into() };
    url.set_query(None);
    url.set_fragment(None);
    url.to_string()
}

fn resolve_api_credentials(backend: &str, opts: &RunOptions) -> Result<(String, String), String> {
    if backend == "google" {
        let endpoint = opts
            .endpoint
            .clone()
            .or_else(|| (!opts.remote_request).then(|| env::var("ASKAI_API_URL").ok()).flatten())
            .filter(|s| !s.trim().is_empty())
            .map(|u| normalize_chat_url(&u))
            .transpose()?
            .unwrap_or_else(|| GOOGLE_OPENAI_URL.to_string());
        let mut key = env::var("GEMINI_API_KEY")
            .or_else(|_| env::var("GOOGLE_API_KEY"))
            .unwrap_or_default()
            .trim()
            .to_string();
        if key.is_empty() {
            for m in ["generativelanguage.googleapis.com", "askai-api"] {
                if let Some((_, Some(pw))) = lookup_netrc(m)? {
                    key = pw;
                    break;
                }
            }
        }
        if key.is_empty() {
            return Err("Missing Gemini API key: set GEMINI_API_KEY or add `machine generativelanguage.googleapis.com` with `password <key>` to ~/.netrc".into());
        }
        return Ok((endpoint, key));
    }
    if opts.netrc_machine != "askai-api" {
        let (login, password) = lookup_netrc(&opts.netrc_machine)?
            .ok_or_else(|| format!("Missing ~/.netrc machine {}", opts.netrc_machine))?;
        let endpoint = opts.endpoint.clone().or(login)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| format!("Missing endpoint URL (login) for ~/.netrc machine {}", opts.netrc_machine))?;
        let key = password.filter(|value| !value.trim().is_empty())
            .ok_or_else(|| format!("Missing password for ~/.netrc machine {}", opts.netrc_machine))?;
        return Ok((normalize_chat_url(&endpoint)?, key));
    }
    let mut endpoint = opts
        .endpoint
        .clone()
        .or_else(|| env::var("ASKAI_API_URL").ok())
        .unwrap_or_default()
        .trim()
        .to_string();
    let mut key = env::var("ASKAI_API_KEY").unwrap_or_default().trim().to_string();
    if endpoint.is_empty() || key.is_empty() {
        if let Some((login, pw)) = lookup_netrc(&opts.netrc_machine)? {
            if endpoint.is_empty() {
                if let Some(u) = login {
                    endpoint = u;
                }
            }
            if key.is_empty() {
                if let Some(p) = pw {
                    key = p;
                }
            }
        }
    }
    if endpoint.is_empty() {
        return Err(format!(
            "Missing API endpoint: pass --endpoint URL, set ASKAI_API_URL, or set `login <url>` under `machine {}` in ~/.netrc",
            opts.netrc_machine
        ));
    }
    if key.is_empty() {
        return Err(format!(
            "Missing API key: set ASKAI_API_KEY or set `password <key>` under `machine {}` in ~/.netrc",
            opts.netrc_machine
        ));
    }
    Ok((normalize_chat_url(&endpoint)?, key))
}

fn legacy_session_name(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') { c } else { '_' })
        .collect()
}

fn session_component(name: &str) -> Result<String, String> {
    if name.is_empty() || name.len() > 100 {
        return Err("API profile and session names must contain 1..100 UTF-8 bytes".into());
    }
    Ok(name.as_bytes().iter().map(|byte| format!("{byte:02x}")).collect())
}

fn read_session(path: &Path) -> Result<Vec<Value>, String> {
    let mut bytes = Vec::new();
    File::open(path).and_then(|file| file.take((MAX_SESSION_BYTES + 1) as u64).read_to_end(&mut bytes))
        .map_err(|e| format!("cannot read session: {e}"))?;
    if bytes.len() > MAX_SESSION_BYTES {
        return Err("existing session exceeds 64 MB; back it up and choose a new session".into());
    }
    serde_json::from_slice(&bytes).map_err(|e| format!("invalid session history: {e}"))
}

fn retain_recent_messages(messages: &mut Vec<Value>, prefix: usize) -> Result<(), String> {
    let sizes: Vec<usize> = messages.iter().map(|v| v.to_string().len() + 1).collect();
    let mut total = sizes.iter().sum::<usize>() + 2;
    let mut first = prefix;
    while (messages.len() - first + prefix > MAX_SESSION_MESSAGES || total > MAX_SESSION_BYTES)
        && messages.len() - first > 2 {
        total -= sizes[first] + sizes[first + 1];
        first += 2;
    }
    if total > MAX_SESSION_BYTES { return Err("session turn exceeds 64 MB limit".into()); }
    messages.drain(prefix..first);
    Ok(())
}

struct ApiSession {
    path: PathBuf,
    _lock: File,
}

fn acquire_session_lock(path: &Path, deadline: Instant) -> Result<File, String> {
    let file = open_private_file(path, false).map_err(|e| format!("cannot open session lock: {e}"))?;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(25));
            }
            Err(std::fs::TryLockError::WouldBlock) => return Err("Time limit reached waiting for session".into()),
            Err(e) => return Err(format!("cannot lock session: {e}")),
        }
    }
}

impl ApiSession {
    fn open(backend: &str, opts: &RunOptions, deadline: Instant) -> Result<Self, String> {
        let root = state_dir();
        private_directory(&root).map_err(|e| format!("cannot create session state: {e}"))?;
        let name = opts.settings.session.as_deref().unwrap_or("last");
        let profile = if backend == "api" { opts.netrc_machine.as_str() } else { backend };
        let encoded_name = session_component(name)?;
        let encoded_profile = session_component(profile)?;
        let dir = root.join("sessions-v2").join(backend).join(encoded_profile);
        private_directory(&dir).map_err(|e| format!("cannot create session state: {e}"))?;
        let path = dir.join(format!("{encoded_name}.json"));
        let lock = acquire_session_lock(&path.with_extension("lock"), deadline)?;
        // Import a previous session once. The global migration lock prevents two
        // different new session identities from both claiming an ambiguous old file.
        if !path.exists() {
            let _migration_lock = acquire_session_lock(&root.join("migration.lock"), deadline)?;
            let legacy_profile = if backend == "api" && profile != "askai-api" {
                format!("api-{}", legacy_session_name(profile))
            } else {
                backend.to_string()
            };
            let old = root.join(format!("{legacy_profile}-{}.json", legacy_session_name(name)));
            if old.is_file() {
                // Do not overwrite or silently discard invalid old history.
                read_session(&old)?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(&old, fs::Permissions::from_mode(0o600))
                        .map_err(|e| format!("cannot protect legacy session: {e}"))?;
                }
                fs::rename(&old, &path).map_err(|e| format!("cannot migrate legacy session: {e}"))?;
            }
        }
        Ok(Self { path, _lock: lock })
    }

    fn history(&self) -> Result<Vec<Value>, String> {
        if self.path.exists() { read_session(&self.path) } else { Ok(Vec::new()) }
    }

    fn save(&self, history: &[Value]) -> Result<(), String> {
        let dir = self.path.parent().ok_or("missing session directory")?;
        let mut temp = tempfile::NamedTempFile::new_in(dir)
            .map_err(|e| format!("cannot create temporary session: {e}"))?;
        serde_json::to_writer(&mut temp, history).map_err(|e| format!("cannot write session: {e}"))?;
        temp.as_file().sync_all().map_err(|e| format!("cannot sync session: {e}"))?;
        temp.persist(&self.path).map_err(|e| format!("cannot save session: {e}"))?;
        Ok(())
    }
}

fn run_openai_compat(
    backend: &str,
    opts: &RunOptions,
    timeout: Duration,
    started: Instant,
) -> Result<(String, RunMetadata), String> {
    let model = resolve_model_alias(backend, opts.settings.model.as_deref())
        .ok_or_else(|| format!("{backend} requires --model <model-id>"))?;
    let (endpoint, api_key) = resolve_api_credentials(backend, opts)?;
    let prompt = build_platform_prompt(opts, false, None);

    let mut messages: Vec<Value> = vec![json!({
        "role": "system",
        "content": response_instructions(&opts.settings)
    })];
    let deadline = started + timeout;
    let session = if opts.settings.turns == "multiturn" {
        let session = ApiSession::open(backend, opts, deadline)?;
        messages.extend(session.history()?);
        Some(session)
    } else {
        None
    };

    if let Some(ref img) = opts.image {
        let b64 = base64::engine::general_purpose::STANDARD.encode(&img.bytes);
        messages.push(json!({
            "role": "user",
            "content": [
                {"type": "text", "text": prompt},
                {"type": "image_url", "image_url": {"url": format!("data:{};base64,{b64}", img.mime)}}
            ]
        }));
    } else {
        messages.push(json!({"role": "user", "content": prompt}));
    }

    if session.is_some() { retain_recent_messages(&mut messages, 1)?; }
    let payload = json!({
        "model": model,
        "messages": messages,
        "stream": false
    });

    let remaining = deadline.checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero()).ok_or("Time limit reached before API request")?;
    let agent = ureq::AgentBuilder::new().redirects(0).build();
    let resp = agent.post(&endpoint)
        .timeout(remaining)
        .set("Authorization", &format!("Bearer {api_key}"))
        .set("User-Agent", "askai/0.2")
        .send_json(&payload);

    let data: Value = match resp {
        Ok(r) => crate::read_json_response(r).map_err(|e| format!("{backend} invalid JSON: {e}"))?,
        Err(ureq::Error::Status(code, r)) => {
            let body = r.into_string().unwrap_or_default();
            let body = body.replace(&api_key, "[REDACTED]");
            return Err(format!("{backend} HTTP {code}: {}", body.chars().take(400).collect::<String>()));
        }
        Err(e) => return Err(format!("{backend} network error: {}", e.to_string().replace(&api_key, "[REDACTED]"))),
    };

    let answer = data
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .replace(&api_key, "[REDACTED]");
    let answer = crate::sanitize_terminal(&answer);

    if let Some(session) = session {
        if !answer.is_empty() {
            let mut hist = messages[1..].to_vec();
            hist.push(json!({"role": "assistant", "content": answer}));
            retain_recent_messages(&mut hist, 0)?;
            session.save(&hist)?;
        }
    }

    append_raw_log_with_secrets(
        opts.settings.raw_log.as_deref(),
        &json!({
            "ts": unix_timestamp_str(),
            "backend": backend,
            "endpoint": loggable_endpoint(&endpoint),
            "model": model,
            "turns": opts.settings.turns,
            "duration_seconds": (started.elapsed().as_secs_f64() * 1000.0).round() / 1000.0,
            "request": payload,
            "response": data,
        }),
        &[&api_key],
    );

    let u = data.get("usage");
    let prompt_tokens = u.and_then(|x| x.get("prompt_tokens")).and_then(Value::as_u64);
    Ok((
        answer,
        RunMetadata {
            model: data.get("model").and_then(Value::as_str).map(String::from).or(Some(model)),
            model_source: Some("runtime".into()),
            usage: TokenUsage {
                input_tokens: prompt_tokens,
                output_tokens: u.and_then(|x| x.get("completion_tokens")).and_then(Value::as_u64),
                total_tokens: u.and_then(|x| x.get("total_tokens")).and_then(Value::as_u64),
                cache_read_tokens: u.and_then(|x| x.pointer("/prompt_tokens_details/cached_tokens")).and_then(Value::as_u64),
            },
            context_tokens: prompt_tokens,
        },
    ))
}

pub fn run_backend(
    backend: &str,
    opts: &RunOptions,
    timeout: Duration,
    started: Instant,
) -> Result<(String, RunMetadata), String> {
    match backend {
        "agy" => run_agy(opts, timeout, started),
        "codex" => run_codex(opts, timeout, started),
        "claude" => run_claude(opts, timeout, started),
        "google" | "api" => run_openai_compat(backend, opts, timeout, started),
        other => Err(format!("unsupported backend '{other}'")),
    }
}
