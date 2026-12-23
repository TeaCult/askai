use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use tempfile::TempDir;
use tiny_http::{Header, Response, Server};

fn bin_path() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_askai"))
}

fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

/// Start a tiny mock OpenAI-compatible server bound directly to port 0 (race-free).
fn start_mock_openai(
    expected_key: &'static str,
    reply_fn: impl Fn(&Value) -> String + Send + Sync + 'static,
) -> (u16, Arc<Mutex<Vec<Value>>>) {
    let server = Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port();
    let log: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let log_bg = Arc::clone(&log);
    let reply_fn = Arc::new(reply_fn);

    thread::spawn(move || {
        for mut req in server.incoming_requests() {
            let auth = req
                .headers()
                .iter()
                .find(|h| h.field.equiv("Authorization"))
                .map(|h| h.value.as_str().to_string())
                .unwrap_or_default();
            let header = Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..]).unwrap();
            if req.url() != "/v1/chat/completions" {
                let _ = req.respond(
                    Response::from_string(r#"{"error":"wrong path"}"#)
                        .with_status_code(404)
                        .with_header(header),
                );
                continue;
            }
            if auth != format!("Bearer {expected_key}") {
                let _ = req.respond(
                    Response::from_string(r#"{"error":"bad key"}"#)
                        .with_status_code(401)
                        .with_header(header),
                );
                continue;
            }
            let mut body = String::new();
            let _ = req.as_reader().read_to_string(&mut body);
            let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            let answer = reply_fn(&parsed);
            log_bg.lock().unwrap().push(parsed.clone());
            let resp = json!({
                "model": parsed.get("model").and_then(Value::as_str).unwrap_or("mock"),
                "choices": [{"message": {"content": answer}}],
                "usage": {"prompt_tokens": 15, "completion_tokens": 5, "total_tokens": 20}
            });
            let _ = req.respond(
                Response::from_string(resp.to_string())
                    .with_status_code(200)
                    .with_header(header),
            );
        }
    });

    (port, log)
}

fn write_netrc(home: &Path, machine: &str, url: &str, key: &str) {
    let p = home.join(".netrc");
    fs::write(&p, format!("machine {machine}\n  login {url}\n  password {key}\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
    }
}

#[test]
fn e2e_default_show_config() {
    let tmp = TempDir::new().unwrap();
    let out = Command::new(bin_path())
        .arg("--show-config")
        .env("HOME", tmp.path())
        .env("XDG_CONFIG_HOME", tmp.path())
        .output()
        .unwrap();
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["backend"], "agy");
    assert_eq!(v["model"], "helium");
    assert_eq!(v["response"], "concise");
    assert_eq!(v["turns"], "oneturn");
    assert_eq!(v["web"], false);
    assert_eq!(v["file_access"], "none");
    assert_eq!(v["verbosity"], 0);
    assert_eq!(v["netrc_machine"], "askai-api");
    assert_eq!(v["os"], "auto");
    assert_eq!(v["arch"], "auto");
    assert_eq!(v["shell"], "auto");
    assert_eq!(v["environment"]["os"], std::env::consts::OS);
    assert_eq!(v["environment"]["arch"], std::env::consts::ARCH);
    assert!(!v["environment"]["shell"].as_str().unwrap().is_empty());
    assert_eq!(v["os_environment_prompt"], "");
    assert_eq!(v["sticky_prompt"], "");
}

#[test]
fn e2e_configurable_verbosity() {
    let (port, _) = start_mock_openai("verbosity-key", |_| "Answer.".into());
    let tmp = TempDir::new().unwrap();
    let config = tmp.path().join("config.json");
    let endpoint = format!("http://127.0.0.1:{port}/v1");
    write_netrc(tmp.path(), "askai-api", &endpoint, "verbosity-key");
    let run = |flags: &[&str]| {
        let output = Command::new(bin_path())
            .args(["--config", config.to_str().unwrap()])
            .args(flags)
            .arg("question")
            .env("HOME", tmp.path())
            .env("XDG_CONFIG_HOME", tmp.path())
            .output()
            .unwrap();
        assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(String::from_utf8_lossy(&output.stdout), "Answer.\n");
        String::from_utf8(output.stderr).unwrap()
    };
    let verbose_line = "backend=api | model=test-model (runtime) | input tokens=15 | cache read tokens=not reported | output tokens=5 | context tokens (last request)=15\n\n";
    fs::write(&config, r#"{"backend":"api","model":"test-model","verbosity":0}"#).unwrap();
    assert_eq!(run(&[]), "");
    assert_eq!(run(&["--verbose"]), verbose_line);
    assert_eq!(run(&["--verbosity", "1"]), verbose_line);
    fs::write(&config, r#"{"backend":"api","model":"test-model","verbosity":1}"#).unwrap();
    assert_eq!(run(&[]), verbose_line);
    assert_eq!(run(&["--quiet"]), "");
    assert_eq!(run(&["--verbosity", "0"]), "");
}

#[test]
fn e2e_named_netrc_api() {
    let (port, seen) = start_mock_openai("named-key", |_| "Named API OK.".into());
    let tmp = TempDir::new().unwrap();
    write_netrc(tmp.path(), "custom-provider", &format!("http://127.0.0.1:{port}/v1"), "named-key");
    let state = tmp.path().join("state");
    let out = Command::new(bin_path())
        .args(["--api", "custom-provider", "--model", "custom-model", "--multiturn", "--session", "check", "--verbose", "say OK"])
        .env("HOME", tmp.path()).env("XDG_CONFIG_HOME", tmp.path())
        .env("XDG_STATE_HOME", &state)
        .env("ASKAI_API_URL", "http://127.0.0.1:1/v1").env("ASKAI_API_KEY", "wrong-key")
        .output().unwrap();
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "Named API OK.");
    assert_eq!(seen.lock().unwrap()[0]["model"], "custom-model");
    let history = state.join("askai/sessions-v2/api/637573746f6d2d70726f7669646572/636865636b.json");
    assert!(history.exists());
    let messages: Value = serde_json::from_slice(&fs::read(history).unwrap()).unwrap();
    assert_eq!(messages.as_array().unwrap().len(), 2);
}

#[test]
fn e2e_google_backend_via_netrc() {
    let (port, seen) = start_mock_openai("gemini-secret-key", |_| "Google API OK.".into());
    let tmp = TempDir::new().unwrap();
    write_netrc(
        tmp.path(),
        "generativelanguage.googleapis.com",
        "unused",
        "gemini-secret-key",
    );
    let out = Command::new(bin_path())
        .args(["--google", "--endpoint", &format!("http://127.0.0.1:{port}/v1"), "say ok"])
        .env("HOME", tmp.path())
        .env("XDG_CONFIG_HOME", tmp.path())
        .env_remove("GEMINI_API_KEY")
        .env_remove("GOOGLE_API_KEY")
        .output()
        .unwrap();
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "Google API OK.");
    let reqs = seen.lock().unwrap();
    assert_eq!(reqs[0]["model"], "gemini-helium");
    let prompt = reqs[0]["messages"][1]["content"].as_str().unwrap();
    assert!(prompt.contains(&format!("\"os\":\"{}\"", std::env::consts::OS)));
    assert!(prompt.contains("\"shell\":"));
}

#[test]
fn e2e_environment_override_and_sticky_prompt() {
    let (port, seen) = start_mock_openai("env-key", |_| "Override OK.".into());
    let tmp = TempDir::new().unwrap();
    write_netrc(tmp.path(), "askai-api", &format!("http://127.0.0.1:{port}/v1"), "env-key");
    let config = tmp.path().join("config.json");
    fs::write(&config, r#"{"backend":"api","model":"m1","os":"windows","arch":"aarch64","shell":"pwsh","os_environment_prompt":"PowerShell 7 on Windows 11","sticky_prompt":"Prefer short commands."}"#).unwrap();
    let out = Command::new(bin_path())
        .args(["--config", config.to_str().unwrap(), "list files"])
        .env("HOME", tmp.path())
        .env("XDG_CONFIG_HOME", tmp.path())
        .output()
        .unwrap();
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let reqs = seen.lock().unwrap();
    let prompt = reqs[0]["messages"][1]["content"].as_str().unwrap();
    assert!(prompt.contains("\"os\":\"windows\""));
    assert!(prompt.contains("\"arch\":\"aarch64\""));
    assert!(prompt.contains("\"shell\":\"pwsh\""));
    assert!(prompt.contains("OS and environment information: PowerShell 7 on Windows 11"));
    assert!(prompt.contains("Additional instructions: Prefer short commands."));
}

#[test]
fn e2e_generic_api_netrc_and_raw_log_no_secret_leak() {
    let (port, seen) = start_mock_openai("super-secret-xyz", |_| {
        "Systemd targets group units into synchronization points.".into()
    });
    let tmp = TempDir::new().unwrap();
    write_netrc(
        tmp.path(),
        "askai-api",
        &format!("http://127.0.0.1:{port}/v1"),
        "super-secret-xyz",
    );
    let raw_log = tmp.path().join("trace.jsonl");

    let out = Command::new(bin_path())
        .args([
            "--api",
            "--model",
            "deepseek-ai/DeepSeek-V3.2",
            "--raw-log",
            &raw_log.to_string_lossy(),
            "what is a systemd target",
        ])
        .env("HOME", tmp.path())
        .env("XDG_CONFIG_HOME", tmp.path())
        .output()
        .unwrap();

    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Systemd targets"));
    let log_text = fs::read_to_string(&raw_log).unwrap();
    assert!(log_text.contains("deepseek-ai/DeepSeek-V3.2"));
    assert!(!log_text.contains("super-secret-xyz"), "API key leaked into raw log!");
    assert_eq!(seen.lock().unwrap().len(), 1);
}

#[test]
fn e2e_piping_tail_and_code_only() {
    let (port, seen) = start_mock_openai("tok-pipe", |_| "df -h /var\nrm -f /var/tmp/old.log".into());
    let tmp = TempDir::new().unwrap();
    write_netrc(tmp.path(), "askai-api", &format!("http://127.0.0.1:{port}/v1"), "tok-pipe");

    let mut child = Command::new(bin_path())
        .args(["--api", "--model", "m1", "--code-only", "-n", "2"])
        .env("HOME", tmp.path())
        .env("XDG_CONFIG_HOME", tmp.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"line1-should-drop\nline2-keep\nERROR: /var disk full\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("df -h /var"));
    assert!(stdout.contains("rm -f /var/tmp/old.log"));

    let reqs = seen.lock().unwrap();
    let user_msg = reqs[0]["messages"][1]["content"].as_str().unwrap();
    assert!(!user_msg.contains("line1-should-drop"), "tail failed to drop old line");
    assert!(user_msg.contains("line2-keep"));
    assert!(user_msg.contains("ERROR: /var disk full"));
}

#[test]
fn e2e_multiturn_session_persists_history() {
    let (port, seen) = start_mock_openai("tok-multi", |req| {
        let count = req["messages"].as_array().map(|a| a.len()).unwrap_or(0);
        format!("Reply with {count} messages.")
    });
    let tmp = TempDir::new().unwrap();
    write_netrc(tmp.path(), "askai-api", &format!("http://127.0.0.1:{port}/v1"), "tok-multi");

    for q in ["first question", "second follow-up"] {
        let out = Command::new(bin_path())
            .args([
                "--api",
                "--model",
                "m1",
                "--multiturn",
                "--session",
                "test-s1",
                q,
            ])
            .env("HOME", tmp.path())
            .env("XDG_CONFIG_HOME", tmp.path())
            .env("XDG_STATE_HOME", tmp.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    }

    let reqs = seen.lock().unwrap();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0]["messages"].as_array().unwrap().len(), 2); // system + user1
    assert_eq!(reqs[1]["messages"].as_array().unwrap().len(), 4); // system + user1 + asst1 + user2
}

#[test]
fn e2e_image_attachment_multimodal_and_serve_remote_auth() {
    let (api_port, seen) = start_mock_openai("tok-srv", |_| "Image received over LAN.".into());
    let tmp = TempDir::new().unwrap();
    write_netrc(tmp.path(), "askai-api", &format!("http://127.0.0.1:{api_port}/v1"), "tok-srv");

    let img_path = tmp.path().join("shot.png");
    fs::write(&img_path, b"\x89PNG\r\n\x1a\nfake-png-bytes").unwrap();

    let srv_port = free_port();
    let mut srv = Command::new(bin_path())
        .args([
            "--serve",
            "--host",
            "127.0.0.1",
            "--port",
            &srv_port.to_string(),
            "--token",
            "lan-secret-99",
        ])
        .env("HOME", tmp.path())
        .env("XDG_CONFIG_HOME", tmp.path())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    // Wait for /health
    let health_url = format!("http://127.0.0.1:{srv_port}/health");
    let mut ready = false;
    for _ in 0..40 {
        if let Ok(r) = ureq::get(&health_url).call() {
            if r.status() == 200 {
                ready = true;
                break;
            }
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(ready, "askai --serve did not come up in time");

    // 1. Unauthorized call must fail with HTTP 401
    let bad = Command::new(bin_path())
        .args([
            "--remote",
            &format!("http://127.0.0.1:{srv_port}"),
            "--token",
            "wrong-token",
            "--api",
            "--model",
            "m1",
            "hi",
        ])
        .env("HOME", tmp.path())
        .output()
        .unwrap();
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("401"));

    // 2. Authorized remote call forwards the image and client environment.
    let client_config = tmp.path().join("client.json");
    fs::write(&client_config, r#"{"os":"windows","shell":"pwsh","sticky_prompt":"Use PowerShell syntax.","os_environment_prompt":"Windows 11."}"#).unwrap();
    let ok = Command::new(bin_path())
        .args([
            "--config",
            client_config.to_str().unwrap(),
            "--remote",
            &format!("http://127.0.0.1:{srv_port}"),
            "--token",
            "lan-secret-99",
            "--api",
            "--model",
            "m1",
            "--image",
            &img_path.to_string_lossy(),
            "describe image",
        ])
        .env("HOME", tmp.path())
        .output()
        .unwrap();

    let _ = srv.kill();
    let _ = srv.wait();

    assert!(ok.status.success(), "stderr: {}", String::from_utf8_lossy(&ok.stderr));
    assert!(String::from_utf8_lossy(&ok.stdout).contains("Image received over LAN."));

    let reqs = seen.lock().unwrap();
    let content = &reqs[0]["messages"][1]["content"];
    assert!(content.is_array(), "expected multimodal content array");
    let prompt = content[0]["text"].as_str().unwrap();
    assert!(prompt.contains("\"os\":\"windows\""));
    assert!(prompt.contains("\"shell\":\"pwsh\""));
    assert!(prompt.contains("Additional instructions: Use PowerShell syntax."));
    assert!(prompt.contains("OS and environment information: Windows 11."));
    assert!(content[1]["image_url"]["url"]
        .as_str()
        .unwrap()
        .starts_with("data:image/png;base64,"));
}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn e2e_screenshot_capture_and_diagnostics() {
    use std::os::unix::fs::PermissionsExt;
    let (port, seen) = start_mock_openai("shot-key", |_| "Screenshot received.".into());
    let tmp = TempDir::new().unwrap();
    write_netrc(tmp.path(), "askai-api", &format!("http://127.0.0.1:{port}/v1"), "shot-key");
    let flameshot = tmp.path().join("flameshot");
    fs::write(&flameshot, "#!/bin/sh\nprintf '\\211PNG\\r\\n\\032\\nfixture'\n").unwrap();
    fs::set_permissions(&flameshot, fs::Permissions::from_mode(0o755)).unwrap();
    let run = || {
        Command::new(bin_path())
            .args(["--api", "--model", "m1", "--shot", "describe the screenshot"])
            .env("HOME", tmp.path())
            .env("XDG_CONFIG_HOME", tmp.path())
            .env("PATH", format!("{}:/usr/bin:/bin", tmp.path().display()))
            .output()
            .unwrap()
    };
    let out = run();
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "Screenshot received.\n");
    assert!(seen.lock().unwrap()[0]["messages"][1]["content"][1]["image_url"]["url"]
        .as_str().unwrap().starts_with("data:image/png;base64,"));
    fs::write(&flameshot, "#!/bin/sh\necho 'Unable to capture screen' >&2\nexit 1\n").unwrap();
    let out = run();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("Unable to capture screen"));
    assert_eq!(seen.lock().unwrap().len(), 1);
}

#[cfg(target_os = "macos")]
#[test]
fn e2e_macos_native_screenshot_and_cancellation() {
    use std::os::unix::fs::PermissionsExt;
    let (port, seen) = start_mock_openai("shot-key", |_| "Screenshot received.".into());
    let tmp = TempDir::new().unwrap();
    write_netrc(tmp.path(), "askai-api", &format!("http://127.0.0.1:{port}/v1"), "shot-key");
    let screencapture = tmp.path().join("screencapture");
    fs::write(
        &screencapture,
        "#!/bin/sh\n[ \"$1\" = \"-i\" ] || exit 2\n[ -n \"$MOCK_SCREENSHOT_CANCEL\" ] && exit 0\nprintf '\\211PNG\\r\\n\\032\\nfixture' > \"$2\"\n",
    ).unwrap();
    fs::set_permissions(&screencapture, fs::Permissions::from_mode(0o755)).unwrap();
    let run = |cancelled: bool| {
        let mut cmd = Command::new(bin_path());
        cmd.args(["--api", "--model", "m1", "--shot", "describe the screenshot"])
            .env("HOME", tmp.path())
            .env("XDG_CONFIG_HOME", tmp.path())
            .env("PATH", format!("{}:/usr/bin:/bin", tmp.path().display()));
        if cancelled { cmd.env("MOCK_SCREENSHOT_CANCEL", "1"); }
        cmd.output().unwrap()
    };
    let out = run(false);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "Screenshot received.\n");
    assert!(seen.lock().unwrap()[0]["messages"][1]["content"][1]["image_url"]["url"]
        .as_str().unwrap().starts_with("data:image/png;base64,"));
    let out = run(true);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("Screenshot cancelled"));
    assert_eq!(seen.lock().unwrap().len(), 1);
}

#[cfg(windows)]
#[test]
fn e2e_windows_native_screenshot_and_cancellation() {
    let (port, seen) = start_mock_openai("shot-key", |_| "Screenshot received.".into());
    let tmp = TempDir::new().unwrap();
    write_netrc(tmp.path(), "askai-api", &format!("http://127.0.0.1:{port}/v1"), "shot-key");
    let source = tmp.path().join("screen_snip.rs");
    let executable = tmp.path().join("powershell.exe");
    fs::write(&source, r#"
fn main() {
    let args: Vec<_> = std::env::args_os().collect();
    assert!(args.iter().any(|arg| arg == "-STA"));
    if std::env::var_os("MOCK_SCREENSHOT_CANCEL").is_some() {
        eprintln!("Screenshot cancelled.");
        std::process::exit(1);
    }
    let path = std::env::var_os("ASKAI_SCREENSHOT_PATH").unwrap();
    std::fs::write(path, b"\x89PNG\r\n\x1a\nfixture").unwrap();
}
"#).unwrap();
    let rustc = std::env::var_os("RUSTC").map(PathBuf::from).unwrap_or_else(|| {
        let installed = PathBuf::from(std::env::var_os("USERPROFILE").unwrap())
            .join(".cargo").join("bin").join("rustc.exe");
        if installed.exists() { installed } else { PathBuf::from("rustc.exe") }
    });
    assert!(Command::new(rustc).arg(&source).arg("-o").arg(&executable)
        .status().unwrap().success());
    let path = std::env::join_paths(std::iter::once(tmp.path().to_path_buf())
        .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap()))).unwrap();
    let run = |cancelled: bool| {
        let mut cmd = Command::new(bin_path());
        cmd.args(["--api", "--model", "m1", "--shot", "describe the screenshot"])
            .env("HOME", tmp.path())
            .env("XDG_CONFIG_HOME", tmp.path())
            .env("PATH", &path);
        if cancelled { cmd.env("MOCK_SCREENSHOT_CANCEL", "1"); }
        cmd.output().unwrap()
    };
    let out = run(false);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stdout).contains("Screenshot received."));
    assert!(seen.lock().unwrap()[0]["messages"][1]["content"][1]["image_url"]["url"]
        .as_str().unwrap().starts_with("data:image/png;base64,"));
    let out = run(true);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("Screenshot cancelled"));
    assert_eq!(seen.lock().unwrap().len(), 1);
}

#[cfg(unix)]
#[test]
fn e2e_mock_cli_zero_bloat_isolation_agy_codex_claude() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new().unwrap();
    let fake_bin = tmp.path().join("bin");
    fs::create_dir_all(&fake_bin).unwrap();
    let orig_home = tmp.path().join("real-home");
    fs::create_dir_all(orig_home.join(".codex")).unwrap();
    fs::write(orig_home.join(".codex/auth.json"), r#"{"token":"ok"}"#).unwrap();

    // Fake agy verifying HOME is isolated and model alias expanded
    let agy = fake_bin.join("agy");
    fs::write(
        &agy,
        format!(
            "#!/bin/sh\n\
             if [ \"$HOME\" = \"{}\" ]; then echo 'HOME NOT ISOLATED' >&2; exit 9; fi\n\
             echo \"$*\" > \"{}\"\n\
             printf '%s\\n' '{{\"event\":\"result\",\"result\":{{\"status\":\"SUCCESS\",\"structured_output\":{{\"answer\":\"AGY isolated OK.\"}},\"usage\":{{\"input_tokens\":10,\"output_tokens\":3}}}}}}'\n",
            orig_home.display(),
            tmp.path().join("agy.args").display()
        ),
    )
    .unwrap();
    fs::set_permissions(&agy, fs::Permissions::from_mode(0o755)).unwrap();

    // Fake codex verifying isolated CODEX_HOME has auth.json and writes --output-last-message
    let codex = fake_bin.join("codex");
    fs::write(
        &codex,
        format!(
            "#!/bin/sh\n\
             if [ ! -e \"$CODEX_HOME/auth.json\" ]; then echo 'NO AUTH IN CODEX_HOME' >&2; exit 8; fi\n\
             echo \"$*\" > \"{}\"\n\
             out=\"\"\n\
             while [ $# -gt 0 ]; do\n\
               if [ \"$1\" = \"--output-last-message\" ]; then shift; out=\"$1\"; fi\n\
               shift\n\
             done\n\
             printf 'Codex isolated OK.\\n' > \"$out\"\n\
             printf '%s\\n' '{{\"type\":\"turn.completed\",\"usage\":{{\"input_tokens\":11,\"output_tokens\":4}}}}'\n",
            tmp.path().join("codex.args").display()
        ),
    )
    .unwrap();
    fs::set_permissions(&codex, fs::Permissions::from_mode(0o755)).unwrap();

    // Fake claude verifying --setting-sources "" --tools "" --no-session-persistence
    let claude = fake_bin.join("claude");
    fs::write(
        &claude,
        format!(
            "#!/bin/sh\n\
             echo \"$*\" > \"{}\"\n\
             printf '%s\\n' '{{\"result\":\"Claude isolated OK.\",\"model\":\"sonnet\",\"usage\":{{\"input_tokens\":9,\"output_tokens\":3}}}}'\n",
            tmp.path().join("claude.args").display()
        ),
    )
    .unwrap();
    fs::set_permissions(&claude, fs::Permissions::from_mode(0o755)).unwrap();

    let path_env = format!("{}:/usr/bin:/bin", fake_bin.display());

    // Test default agy (single turn, no --json-schema)
    let out_agy = Command::new(bin_path())
        .arg("test agy")
        .env("HOME", &orig_home)
        .env("XDG_CONFIG_HOME", &orig_home)
        .env("PATH", &path_env)
        .output()
        .unwrap();
    assert!(out_agy.status.success(), "agy stderr: {}", String::from_utf8_lossy(&out_agy.stderr));
    assert_eq!(String::from_utf8_lossy(&out_agy.stdout).trim(), "AGY isolated OK.");
    assert!(out_agy.stderr.is_empty());
    let agy_args = fs::read_to_string(tmp.path().join("agy.args")).unwrap();
    assert!(agy_args.contains("--model gemini-helium-medium"));
    assert!(agy_args.contains("--disable-slash-commands"));
    assert!(!agy_args.contains("--json-schema"));
    assert!(agy_args.contains("--agent askai-lean"));

    // Test codex with alias sol
    let out_codex = Command::new(bin_path())
        .args(["--codex", "--model", "sol", "test codex"])
        .env("HOME", &orig_home)
        .env("XDG_CONFIG_HOME", &orig_home)
        .env("PATH", &path_env)
        .output()
        .unwrap();
    assert!(out_codex.status.success(), "codex stderr: {}", String::from_utf8_lossy(&out_codex.stderr));
    assert_eq!(String::from_utf8_lossy(&out_codex.stdout).trim(), "Codex isolated OK.");
    let codex_args = fs::read_to_string(tmp.path().join("codex.args")).unwrap();
    assert!(codex_args.contains("--model gpt-6.2-sol"));
    assert!(codex_args.contains("--ignore-user-config"));
    assert!(codex_args.contains("--ephemeral"));
    assert!(codex_args.contains("model_instructions_file="));
    assert!(codex_args.contains("--no-subagents"));

    // Requests for tools retain the standard agent instructions.
    for backend in ["agy", "codex"] {
        let output = Command::new(bin_path())
            .args(["--backend", backend, "--web", "test web"])
            .env("HOME", &orig_home)
            .env("XDG_CONFIG_HOME", &orig_home)
            .env("PATH", &path_env)
            .output()
            .unwrap();
        assert!(output.status.success(), "{backend} stderr: {}", String::from_utf8_lossy(&output.stderr));
        let args = fs::read_to_string(tmp.path().join(format!("{backend}.args"))).unwrap();
        assert!(!args.contains("--agent askai-lean"));
        assert!(!args.contains("model_instructions_file="));
        if backend == "agy" {
            assert!(args.contains("--mode plan"));
            assert!(args.contains("--sandbox"));
        }
    }

    // Explicit file inspection enables Codex's shell tool under its read-only sandbox.
    let out_files = Command::new(bin_path())
        .args(["--codex", "--files", "read file"])
        .env("HOME", &orig_home)
        .env("XDG_CONFIG_HOME", &orig_home)
        .env("PATH", &path_env)
        .output().unwrap();
    assert!(out_files.status.success());
    let codex_files = fs::read_to_string(tmp.path().join("codex.args")).unwrap();
    assert!(codex_files.contains("--enable shell_tool"));
    assert!(codex_files.contains("--sandbox read-only"));
    assert!(codex_files.contains("File inspection is enabled"));

    // Test claude
    let out_claude = Command::new(bin_path())
        .args(["--claudecode", "--model", "sonnet", "test claude"])
        .env("HOME", &orig_home)
        .env("XDG_CONFIG_HOME", &orig_home)
        .env("PATH", &path_env)
        .output()
        .unwrap();
    assert!(out_claude.status.success(), "claude stderr: {}", String::from_utf8_lossy(&out_claude.stderr));
    assert_eq!(String::from_utf8_lossy(&out_claude.stdout).trim(), "Claude isolated OK.");
    let claude_args = fs::read_to_string(tmp.path().join("claude.args")).unwrap();
    assert!(claude_args.contains("--setting-sources"));
    assert!(claude_args.contains("--no-session-persistence"));
}

#[cfg(unix)]
#[test]
fn e2e_agy_native_image_and_usage() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new().unwrap();
    let fake = tmp.path().join("agy");
    let trace = tmp.path().join("acp.jsonl");
    fs::write(&fake, r#"#!/bin/sh
test "$1" = acp || exit 2
test -f "$HOME/.agents/agents/askai-lean.md" || exit 3
read_request() { IFS= read -r line; printf '%s\n' "$line" >> "$ASKAI_TEST_ACP_TRACE"; }
read_request
printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"agentCapabilities":{"promptCapabilities":{"image":true}}}}'
read_request
printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"test-session"}}'
read_request
printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{}}'
read_request
printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"A red rectangle and blue circle."}}}}'
printf '%s\n' '{"jsonrpc":"2.0","id":4,"result":{"stopReason":"end_turn","usage":{"inputTokens":1607,"outputTokens":25,"cachedReadTokens":100,"totalTokens":1632}}}'
"#).unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let fixture = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/shapes.png");
    let run = |flags: &[&str]| Command::new(bin_path())
        .args(["--agy", "--model", "helium", "--verbose"])
        .args(flags).arg("describe")
        .env("PATH", format!("{}:/usr/bin:/bin", tmp.path().display()))
        .env("ASKAI_TEST_ACP_TRACE", &trace)
        .env("ASKAI_TEST_IMAGE_PATH", fixture)
        .env("HOME", tmp.path())
        .env("XDG_CONFIG_HOME", tmp.path())
        .output().unwrap();
    let out = run(&["--image", fixture]);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "A red rectangle and blue circle.");
    let usage = String::from_utf8_lossy(&out.stderr);
    assert!(usage.contains("input tokens=1607 | cache read tokens=100 | output tokens=25 | context tokens (last request)=1707"));
    let requests: Vec<Value> = fs::read_to_string(&trace).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    assert_eq!(requests[2]["params"]["modelId"], "gemini-helium-medium");
    assert_eq!(requests[3]["params"]["prompt"][1]["type"], "image");
    assert_eq!(requests[3]["params"]["prompt"][1]["mimeType"], "image/png");
    assert!(!requests[3]["params"]["prompt"][1]["data"].as_str().unwrap().is_empty());
    #[cfg(not(target_os = "macos"))]
    {
        let flameshot = tmp.path().join("flameshot");
        fs::write(&flameshot, "#!/bin/sh\ncat \"$ASKAI_TEST_IMAGE_PATH\"\n").unwrap();
        fs::set_permissions(&flameshot, fs::Permissions::from_mode(0o755)).unwrap();
        let out = run(&["--shot"]);
        assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "A red rectangle and blue circle.");
        let requests: Vec<Value> = fs::read_to_string(&trace).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        assert_eq!(requests[7]["params"]["prompt"][1], requests[3]["params"]["prompt"][1]);
    }
}

fn assert_live_token_budget(out: &std::process::Output, provider: &str, max_input: u64) -> String {
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stderr: {stderr}");
    let usage = stderr.lines().find(|line| line.starts_with("backend=")).expect("missing usage");
    let metric = |name: &str| usage.split(" | ").find_map(|field| field.strip_prefix(name))
        .and_then(|value| value.parse::<u64>().ok());
    let fresh_or_total = metric("input tokens=").expect("missing input tokens");
    let cached = metric("cache read tokens=").unwrap_or(0);
    let total = if provider == "agy" { fresh_or_total + cached } else { fresh_or_total };
    assert!(total <= max_input, "{provider}: {total} input tokens exceeds {max_input}; {usage}");
    assert!(metric("output tokens=").unwrap_or(0) > 0, "missing output tokens: {usage}");
    println!("{usage} | input budget={max_input}");
    let answer = String::from_utf8_lossy(&out.stdout).trim().to_string();
    assert!(!answer.is_empty());
    answer
}

#[test]
#[ignore]
fn e2e_live_agy_helium_linux() {
    let out = Command::new(bin_path())
        .args(["--agy", "--model", "helium", "--oneturn", "--no-web", "--no-files", "--verbose", "--code-only", "list listening tcp ports on linux"])
        .output().unwrap();
    let answer = assert_live_token_budget(&out, "agy", 1200);
    assert!(!answer.contains("```"));
    assert_eq!(answer.lines().count(), 1);
}

#[test]
#[ignore]
fn e2e_live_agy_image_budget() {
    let out = Command::new(bin_path())
        .args(["--agy", "--model", "helium", "--oneturn", "--no-web", "--no-files", "--verbose", "--image", concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/shapes.png"), "Describe the shapes and colors in this image."])
        .output().unwrap();
    let answer = assert_live_token_budget(&out, "agy", 3500).to_lowercase();
    assert!(answer.contains("red") && answer.contains("blue"), "{answer}");
    assert!((answer.contains("rectangle") || answer.contains("square")) && (answer.contains("circle") || answer.contains("oval") || answer.contains("ellipse")), "{answer}");
}

#[test]
#[ignore]
fn e2e_live_codex_sol_budget() {
    let out = Command::new(bin_path())
        .args(["--codex", "--model", "sol", "--oneturn", "--no-web", "--no-files", "--verbose", "What does pwd do?"])
        .output().unwrap();
    assert_live_token_budget(&out, "codex", 5000);
}

#[test]
#[ignore]
fn e2e_live_deepinfra_flash_budget() {
    let state = TempDir::new().unwrap();
    let run = |question: &str| Command::new(bin_path())
        .args(["--api", "deepinfra", "--model", "deepseek-ai/DeepSeek-V4.1-Flash-1214", "--multiturn", "--session", "token-test", "--verbose", question])
        .env("XDG_STATE_HOME", state.path()).output().unwrap();
    assert!(assert_live_token_budget(&run("Pick the number 42."), "api", 600).contains("42"));
    assert!(assert_live_token_budget(&run("What number did you pick?"), "api", 800).contains("42"));
}

#[test]
fn e2e_configurable_colors_and_pipe_safety() {
    let (port, _seen) = start_mock_openai("col-key", |_| "ss -tlnp".into());
    let tmp = TempDir::new().unwrap();
    write_netrc(tmp.path(), "askai-api", &format!("http://127.0.0.1:{port}/v1"), "col-key");

    // 1. Default auto mode emits zero ANSI escapes when stdout/stderr are piped
    let auto_out = Command::new(bin_path())
        .args(["--api", "--model", "m1", "--verbose", "--code-only", "list ports"])
        .env("HOME", tmp.path())
        .env("XDG_CONFIG_HOME", tmp.path())
        .output()
        .unwrap();
    assert!(auto_out.status.success());
    let auto_stdout = String::from_utf8_lossy(&auto_out.stdout);
    let auto_stderr = String::from_utf8_lossy(&auto_out.stderr);
    assert!(!auto_stdout.contains("\x1b["), "auto stdout should not contain ANSI when piped: {auto_stdout:?}");
    assert!(!auto_stderr.contains("\x1b["), "auto stderr should not contain ANSI when piped: {auto_stderr:?}");

    // 2. color=always uses default purple info + mustard code-only
    let cfg_default = tmp.path().join("color-always.json");
    fs::write(&cfg_default, r#"{"color":"always"}"#).unwrap();
    let always_out = Command::new(bin_path())
        .args(["--config", cfg_default.to_str().unwrap(), "--api", "--model", "m1", "--verbose", "--code-only", "list ports"])
        .env("HOME", tmp.path())
        .env("XDG_CONFIG_HOME", tmp.path())
        .output()
        .unwrap();
    assert!(always_out.status.success(), "{}", String::from_utf8_lossy(&always_out.stderr));
    let always_stdout = String::from_utf8_lossy(&always_out.stdout);
    let always_stderr = String::from_utf8_lossy(&always_out.stderr);
    assert!(always_stdout.contains("\x1b[38;5;178mss -tlnp\x1b[0m"), "expected mustard code: {always_stdout:?}");
    assert!(always_stderr.contains("\x1b[38;5;141mbackend=api"), "expected purple info: {always_stderr:?}");

    // 3. Custom named & hex colors from config override defaults
    let cfg_custom = tmp.path().join("color-custom.json");
    fs::write(
        &cfg_custom,
        r##"{"color":"always","colors":{"info":"cyan","code":"#e3b341","answer":"green","error":"magenta"}}"##,
    ).unwrap();
    let custom_out = Command::new(bin_path())
        .args(["--config", cfg_custom.to_str().unwrap(), "--api", "--model", "m1", "--verbose", "--code-only", "list ports"])
        .env("HOME", tmp.path())
        .env("XDG_CONFIG_HOME", tmp.path())
        .output()
        .unwrap();
    assert!(custom_out.status.success(), "{}", String::from_utf8_lossy(&custom_out.stderr));
    assert!(String::from_utf8_lossy(&custom_out.stdout).contains("\x1b[38;2;227;179;65mss -tlnp\x1b[0m"));
    assert!(String::from_utf8_lossy(&custom_out.stderr).contains("\x1b[36mbackend=api"));
}


#[test]
fn e2e_lan_requires_token_and_explicit_http_opt_in() {
    let tmp = TempDir::new().unwrap();
    for args in [
        vec!["--serve", "--host", "0.0.0.0", "--port", "0"],
        vec!["--serve", "--host", "0.0.0.0", "--port", "0", "--token", "test-token"],
        vec!["--serve", "--host", "127.0.0.1", "--port", "0", "--token", ""],
    ] {
        let output = Command::new(bin_path())
            .args(args)
            .env("HOME", tmp.path())
            .env("XDG_CONFIG_HOME", tmp.path())
            .env_remove("ASKAI_TOKEN")
            .output().unwrap();
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("token") || stderr.contains("--allow-insecure-lan"), "{stderr}");
    }
}

#[test]
fn e2e_remote_approved_profiles_and_no_endpoint_overrides() {
    let (api_port, seen) = start_mock_openai("approved-key", |_| "approved".into());
    let (blocked_port, blocked) = start_mock_openai("approved-key", |_| "blocked".into());
    let tmp = TempDir::new().unwrap();
    fs::write(tmp.path().join(".netrc"), format!(
        "machine approved\n  login http://127.0.0.1:{api_port}/v1\n  password approved-key\n         machine secret-other\n  login http://127.0.0.1:{blocked_port}/v1\n  password approved-key\n"
    )).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(tmp.path().join(".netrc"), fs::Permissions::from_mode(0o600)).unwrap();
    }
    let srv_port = free_port();
    let mut srv = Command::new(bin_path())
        .args(["--serve", "--port", &srv_port.to_string(), "--token", "test-token", "--allow-api-profile", "approved"])
        .env("HOME", tmp.path()).env("XDG_CONFIG_HOME", tmp.path())
        .env_remove("ASKAI_API_URL").env_remove("ASKAI_API_KEY")
        .stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let base = format!("http://127.0.0.1:{srv_port}");
    let _guard = ServerGuard(&mut srv);
    let health = format!("{base}/health");
    assert!((0..40).any(|_| {
        if ureq::get(&health).call().is_ok() { true } else {
            thread::sleep(Duration::from_millis(50)); false
        }
    }));
    let ask = |request: Value| {
        ureq::post(&format!("{base}/ask")).set("Authorization", "Bearer test-token")
            .send_json(request).map_err(|e| match e {
                ureq::Error::Status(code, _) => code,
                _ => 0,
            })
    };
    let reply: Value = ask(json!({
        "backend": "api", "netrc_machine": "approved", "model": "m", "question": "test"
    })).unwrap().into_json().unwrap();
    assert_eq!(reply["answer"], "approved");
    for request in [
        json!({"backend":"api","netrc_machine":"secret-other","model":"m","question":"test"}),
        json!({"backend":"api","netrc_machine":"approved","model":"m","question":"test",
            "endpoint":format!("http://127.0.0.1:{blocked_port}/v1")}),
        json!({"backend":"google","model":"m","question":"test",
            "endpoint":format!("http://127.0.0.1:{blocked_port}/v1")}),
        json!({"backend":"agy","web":true,"question":"test"}),
        json!({"backend":"agy","turns":"multiturn","question":"test"}),
    ] {
        assert!(matches!(ask(request), Err(403)));
    }
    assert_eq!(seen.lock().unwrap().len(), 1);
    assert!(blocked.lock().unwrap().is_empty());
    let standalone = Command::new(bin_path())
        .args(["--api", "approved", "--endpoint", &format!("http://127.0.0.1:{api_port}/v1"), "--model", "m", "test"])
        .env("HOME", tmp.path()).env("XDG_CONFIG_HOME", tmp.path()).output().unwrap();
    assert!(standalone.status.success(), "{}", String::from_utf8_lossy(&standalone.stderr));
}

struct ServerGuard<'a>(&'a mut std::process::Child);
impl Drop for ServerGuard<'_> {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn e2e_concurrent_sessions_and_legacy_migration() {
    let (port, seen) = start_mock_openai("session-key", |_| {
        thread::sleep(Duration::from_millis(40));
        "ok".into()
    });
    let tmp = TempDir::new().unwrap();
    write_netrc(tmp.path(), "askai-api", &format!("http://127.0.0.1:{port}/v1"), "session-key");
    let root = tmp.path().join("askai");
    fs::create_dir_all(&root).unwrap();
    let legacy = root.join("api-old.json");
    fs::write(&legacy, r#"[{"role":"user","content":"old question"},{"role":"assistant","content":"old answer"}]"#).unwrap();
    let run = |name: &str, question: &str| {
        Command::new(bin_path())
            .args(["--api", "--model", "m", "--multiturn", "--session", name, question])
            .env("HOME", tmp.path()).env("XDG_CONFIG_HOME", tmp.path()).env("XDG_STATE_HOME", tmp.path())
            .stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap()
    };
    let check = |child: std::process::Child| {
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    };
    check(run("old", "resume"));
    assert!(!legacy.exists());
    let a = run("parallel", "first");
    let b = run("parallel", "second");
    check(a); check(b);
    check(run("name/a", "different one"));
    check(run("name_a", "different two"));
    let reqs = seen.lock().unwrap();
    assert_eq!(reqs[0]["messages"][1]["content"], "old question");
    assert_eq!(reqs[1]["messages"].as_array().unwrap().len(), 2);
    assert_eq!(reqs[2]["messages"].as_array().unwrap().len(), 4);
    assert_eq!(reqs[3]["messages"].as_array().unwrap().len(), 2);
    assert_eq!(reqs[4]["messages"].as_array().unwrap().len(), 2);
}

#[test]
fn e2e_trace_redacts_echoed_api_key_and_protects_file() {
    let (port, _seen) = start_mock_openai("trace-test-key", |_| "echo trace-test-key".into());
    let tmp = TempDir::new().unwrap();
    write_netrc(tmp.path(), "askai-api", &format!("http://127.0.0.1:{port}/v1"), "trace-test-key");
    let trace = tmp.path().join("trace.jsonl");
    let out = Command::new(bin_path())
        .args(["--api", "--model", "m", "--raw-log", trace.to_str().unwrap(), "trace test"])
        .env("HOME", tmp.path()).env("XDG_CONFIG_HOME", tmp.path()).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!String::from_utf8_lossy(&out.stdout).contains("trace-test-key"));
    let log = fs::read_to_string(&trace).unwrap();
    assert!(!log.contains("trace-test-key"));
    assert!(log.contains("[REDACTED]"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(trace).unwrap().permissions().mode() & 0o777, 0o600);
    }
}


#[test]
fn e2e_credentials_do_not_follow_http_redirects() {
    let (target_port, target_seen) = start_mock_openai("redirect-test-key", |_| "redirected".into());
    let upstream = Server::http("127.0.0.1:0").unwrap();
    let port = upstream.server_addr().to_ip().unwrap().port();
    thread::spawn(move || {
        if let Ok(mut req) = upstream.recv() {
            let mut body = String::new();
            let _ = req.as_reader().read_to_string(&mut body);
            let location = format!("http://127.0.0.1:{target_port}/v1/chat/completions");
            let _ = req.respond(Response::from_string("redirect")
                .with_status_code(307)
                .with_header(Header::from_bytes("Location", location).unwrap()));
        }
    });
    let tmp = TempDir::new().unwrap();
    write_netrc(tmp.path(), "askai-api", &format!("http://127.0.0.1:{port}/v1"), "redirect-test-key");
    let output = Command::new(bin_path())
        .args(["--api", "--model", "m", "test"])
        .env("HOME", tmp.path()).env("XDG_CONFIG_HOME", tmp.path()).output().unwrap();
    assert!(!output.status.success(), "redirect unexpectedly followed");
    assert!(target_seen.lock().unwrap().is_empty());
}

#[test]
fn e2e_api_prompt_and_terminal_control_sanitization() {
    let (port, seen) = start_mock_openai("fixture-key", |_| {
        "safe \x1b[31mred\x1b[0m \x1b]52;c;Zml4dHVyZQ==\x07text\u{009b}2J".into()
    });
    let tmp = TempDir::new().unwrap();
    write_netrc(tmp.path(), "askai-api", &format!("http://127.0.0.1:{port}/v1"), "fixture-key");
    fs::write(tmp.path().join("config.json"), r#"{"models":{"api":"fixture-model"}}"#).unwrap();
    let output = Command::new(bin_path()).args(["--config", tmp.path().join("config.json").to_str().unwrap(),
        "--api", "question with spaces"])
        .env("HOME", tmp.path()).env("XDG_CONFIG_HOME", tmp.path())
        .env_remove("ASKAI_API_URL").env_remove("ASKAI_API_KEY").output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "safe red text");
    let calls = seen.lock().unwrap();
    assert_eq!(calls[0]["model"], "fixture-model");
    assert!(calls[0]["messages"].to_string().contains("question with spaces"));
}

#[test]
fn e2e_remote_inherits_host_defaults_and_protects_agent_modes() {
    let (port, seen) = start_mock_openai("host-key", |_| "host API".into());
    let host = TempDir::new().unwrap();
    let client = TempDir::new().unwrap();
    write_netrc(host.path(), "host-profile", &format!("http://127.0.0.1:{port}/v1"), "host-key");
    let config = host.path().join("config.json");
    fs::write(&config, r#"{"backend":"api","models":{"api":"host-model"},"netrc_machine":"host-profile","timeout":5}"#).unwrap();
    let srv_port = free_port();
    let mut srv = Command::new(bin_path()).args(["--serve", "--config", config.to_str().unwrap(),
        "--port", &srv_port.to_string(), "--token", "test-token"])
        .env("HOME", host.path()).env("XDG_CONFIG_HOME", host.path())
        .env_remove("ASKAI_API_URL").env_remove("ASKAI_API_KEY")
        .stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let _guard = ServerGuard(&mut srv);
    let base = format!("http://127.0.0.1:{srv_port}");
    assert!((0..40).any(|_| {
        if ureq::get(&format!("{base}/health")).call().is_ok() { true }
        else { thread::sleep(Duration::from_millis(50)); false }
    }));
    let out = Command::new(bin_path()).args(["--remote", &base, "--token", "test-token", "question"])
        .env("HOME", client.path()).env("XDG_CONFIG_HOME", client.path())
        .output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "host API");
    assert_eq!(seen.lock().unwrap()[0]["model"], "host-model");
    for backend in ["agy", "codex", "claude"] {
        for request in [json!({"backend":backend,"question":"q","web":true}),
            json!({"backend":backend,"question":"q","turns":"multiturn"})] {
            assert!(matches!(ureq::post(&format!("{base}/ask")).set("Authorization", "Bearer test-token")
                .send_json(request), Err(ureq::Error::Status(403, _))));
        }
    }
    // Explicit timeout continues to be constrained by the server.
    assert!(matches!(ureq::post(&format!("{base}/ask")).set("Authorization", "Bearer test-token")
        .send_json(json!({"question":"q","timeout":6})), Err(ureq::Error::Status(400, _))));
}

#[test]
fn e2e_model_switch_and_lossy_bounded_stdin() {
    let (port, seen) = start_mock_openai("fixture-key", |_| "OK".into());
    let tmp = TempDir::new().unwrap();
    write_netrc(tmp.path(), "askai-api", &format!("http://127.0.0.1:{port}/v1"), "fixture-key");
    let config = tmp.path().join("config.json");
    fs::write(&config, r#"{"backend":"agy","model":"neon","models":{"api":"api-default"}}"#).unwrap();
    let mut cli = Command::new(bin_path()).args(["--config", config.to_str().unwrap(), "--api", "question"])
        .env("HOME", tmp.path()).env("XDG_CONFIG_HOME", tmp.path())
        .env_remove("ASKAI_API_URL").env_remove("ASKAI_API_KEY")
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let mut input = vec![b'x'; 150000];
    input.extend_from_slice(b"\xff ending");
    // Use an explicit question rather than the ambiguous context-only named-profile form.
    // The API flag's lone positional is a profile when stdin supplies context.
    drop(cli.stdin.take());
    let output = cli.wait_with_output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let mut cli = Command::new(bin_path()).args(["--config", config.to_str().unwrap(), "--api", "--model", "api-default", "question"])
        .env("HOME", tmp.path()).env("XDG_CONFIG_HOME", tmp.path())
        .env_remove("ASKAI_API_URL").env_remove("ASKAI_API_KEY")
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    use std::io::Write;
    cli.stdin.take().unwrap().write_all(&input).unwrap();
    let output = cli.wait_with_output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let requests = seen.lock().unwrap();
    assert_eq!(requests[0]["model"], "api-default");
    let text = requests[1]["messages"].to_string();
    assert!(text.contains("truncated") && text.contains("� ending"));
    assert!(text.len() < 101_000);
}

#[cfg(unix)]
#[test]
fn e2e_private_trace_rejects_symlink_and_netrc_permissions() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let (port, _) = start_mock_openai("fixture-key", |_| "OK".into());
    let tmp = TempDir::new().unwrap();
    write_netrc(tmp.path(), "askai-api", &format!("http://127.0.0.1:{port}/v1"), "fixture-key");
    let netrc = tmp.path().join(".netrc");
    fs::set_permissions(&netrc, fs::Permissions::from_mode(0o644)).unwrap();
    let run = |extra: &[&str]| Command::new(bin_path()).args(["--api", "--model", "fixture"])
        .args(extra).arg("question")
        .env("HOME", tmp.path()).env("XDG_CONFIG_HOME", tmp.path())
        .env_remove("ASKAI_API_URL").env_remove("ASKAI_API_KEY").output().unwrap();
    let output = run(&[]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("chmod 600"));
    fs::set_permissions(&netrc, fs::Permissions::from_mode(0o600)).unwrap();
    let target = tmp.path().join("target");
    let link = tmp.path().join("trace");
    fs::write(&target, "unchanged").unwrap();
    symlink(&target, &link).unwrap();
    let output = run(&["--raw-log", link.to_str().unwrap()]);
    assert!(output.status.success());
    assert_eq!(fs::read_to_string(target).unwrap(), "unchanged");
}

#[cfg(unix)]
#[test]
fn e2e_timeout_terminates_provider_descendants() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new().unwrap();
    let marker = tmp.path().join("late");
    let claude = tmp.path().join("claude");
    fs::write(&claude, format!("#!/bin/sh\n(sleep 2; touch '{}') &\nsleep 10\n", marker.display())).unwrap();
    fs::set_permissions(&claude, fs::Permissions::from_mode(0o700)).unwrap();
    let output = Command::new(bin_path()).args(["--claude", "--timeout", "1", "question"])
        .env("PATH", format!("{}:/usr/bin:/bin", tmp.path().display()))
        .env("HOME", tmp.path()).env("XDG_CONFIG_HOME", tmp.path()).output().unwrap();
    assert_eq!(output.status.code(), Some(124));
    thread::sleep(Duration::from_millis(1300));
    assert!(!marker.exists(), "provider descendant survived timeout");
}

#[test]
fn e2e_session_retains_recent_complete_turns() {
    let (port, seen) = start_mock_openai("fixture-key", |_| "new reply".into());
    let tmp = TempDir::new().unwrap();
    write_netrc(tmp.path(), "askai-api", &format!("http://127.0.0.1:{port}/v1"), "fixture-key");
    let state = tmp.path().join("askai/sessions-v2/api/61736b61692d617069");
    fs::create_dir_all(&state).unwrap();
    let history = state.join("74657374.json");
    let mut messages = Vec::new();
    for turn in 0..100 {
        messages.push(json!({"role":"user","content":format!("question-{turn}")}));
        messages.push(json!({"role":"assistant","content":format!("reply-{turn}")}));
    }
    fs::write(&history, serde_json::to_vec(&messages).unwrap()).unwrap();
    let output = Command::new(bin_path()).args(["--api", "--model", "fixture", "--multiturn", "--session", "test", "latest question"])
        .env("HOME", tmp.path()).env("XDG_CONFIG_HOME", tmp.path()).env("XDG_STATE_HOME", tmp.path())
        .env_remove("ASKAI_API_URL").env_remove("ASKAI_API_KEY").output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let requests = seen.lock().unwrap();
    let request = requests[0]["messages"].as_array().unwrap();
    assert_eq!(request.len(), 200);
    assert_eq!(request[1]["content"], "question-1");
    let saved: Vec<Value> = serde_json::from_slice(&fs::read(history).unwrap()).unwrap();
    assert_eq!(saved.len(), 200);
    assert_eq!(saved.last().unwrap()["content"], "new reply");
}

#[test]
fn e2e_provider_response_size_limit() {
    let (port, _) = start_mock_openai("fixture-key", |_| "x".repeat(16_000_001));
    let tmp = TempDir::new().unwrap();
    write_netrc(tmp.path(), "askai-api", &format!("http://127.0.0.1:{port}/v1"), "fixture-key");
    let output = Command::new(bin_path()).args(["--api", "--model", "fixture", "question"])
        .env("HOME", tmp.path()).env("XDG_CONFIG_HOME", tmp.path())
        .env_remove("ASKAI_API_URL").env_remove("ASKAI_API_KEY").output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("16 MB limit"));
}

#[test]
fn e2e_gateway_rejects_slow_and_oversized_requests() {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    let tmp = TempDir::new().unwrap();
    let port = free_port();
    let mut server = Command::new(bin_path()).args(["--serve", "--port", &port.to_string(), "--token", "test-token"])
        .env("HOME", tmp.path()).env("XDG_CONFIG_HOME", tmp.path())
        .stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let _guard = ServerGuard(&mut server);
    let base = format!("http://127.0.0.1:{port}");
    assert!((0..40).any(|_| {
        if ureq::get(&format!("{base}/health")).call().is_ok() { true }
        else { thread::sleep(Duration::from_millis(50)); false }
    }));
    let send = |text: &str| {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(40))).unwrap();
        stream.write_all(text.as_bytes()).unwrap();
        stream
    };
    let headers = "POST /ask HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer test-token\r\n";
    let mut slow_headers = send("POST /ask HTTP/1.1\r\nHost:");
    let mut slow_body = send(&format!("{headers}Content-Length: 100\r\n\r\n{{"));
    let oversized = format!("{headers}Content-Length: 20000001\r\n\r\n");
    let mut stream = send(&oversized);
    let mut reply = String::new();
    stream.read_to_string(&mut reply).unwrap();
    assert!(reply.contains("400 Bad Request"), "{reply}");
    let started = std::time::Instant::now();
    let mut first = [0; 128];
    match slow_headers.read(&mut first) {
        Ok(0) => {},
        Ok(n) => assert!(String::from_utf8_lossy(&first[..n]).contains("408")),
        Err(e) => assert!(matches!(e.kind(), std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted), "{e}"),
    }
    assert!(started.elapsed() < Duration::from_secs(18));
    reply.clear();
    slow_body.read_to_string(&mut reply).unwrap();
    assert!(reply.contains("408 Request Timeout"), "{reply}");
    assert!(ureq::get(&format!("{base}/health")).call().is_ok());
}
