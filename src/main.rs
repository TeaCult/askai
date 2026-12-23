mod backends;
mod server;

use base64::Engine;
use clap::{ArgGroup, Parser};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

pub const BACKENDS: &[&str] = &["google", "agy", "codex", "claude", "api"];
pub const MAX_STDIN_BYTES: usize = 100_000;
pub const MAX_IMAGE_BYTES: usize = 15_000_000;
pub const MAX_RESPONSE_BYTES: usize = 16_000_000;

pub fn read_json_response(response: ureq::Response) -> Result<Value, String> {
    let mut bytes = Vec::new();
    response.into_reader().take((MAX_RESPONSE_BYTES + 1) as u64).read_to_end(&mut bytes)
        .map_err(|e| format!("response read failed: {e}"))?;
    if bytes.len() > MAX_RESPONSE_BYTES { return Err("response exceeds 16 MB limit".into()); }
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}


#[derive(Parser, Debug, Clone)]
#[command(
    name = "askai",
    version,
    about = "Lean cross-platform CLI assistant for short terminal tasks; never executes commands."
)]
#[command(group(ArgGroup::new("source_group").args(["backend", "google", "agy", "codex", "claude", "api"])))]
#[command(group(ArgGroup::new("turn_group").args(["oneturn", "multiturn"])))]
#[command(group(ArgGroup::new("file_group").args(["files", "all_files", "no_files"])))]
#[command(group(ArgGroup::new("img_group").args(["shot", "image"])))]
pub struct Cli {
    /// JSON settings file (also ASKAI_CONFIG)
    #[arg(long, value_name = "PATH", env = "ASKAI_CONFIG")]
    pub config: Option<PathBuf>,

    /// Print effective settings as JSON and exit
    #[arg(long)]
    pub show_config: bool,

    /// Select backend (google|agy|codex|claude|api|auto)
    #[arg(long = "source", visible_aliases = ["backend", "tool", "agent"], env = "ASKAI_BACKEND")]
    pub backend: Option<String>,

    /// Use Google Gemini OpenAI-compatible API via ~/.netrc or GEMINI_API_KEY
    #[arg(long, visible_aliases = ["gemini", "googleapis"])]
    pub google: bool,

    /// Use Antigravity CLI subscription (default)
    #[arg(long)]
    pub agy: bool,

    /// Use Codex CLI
    #[arg(long)]
    pub codex: bool,

    /// Use Claude Code CLI
    #[arg(long, visible_alias = "claudecode")]
    pub claude: bool,

    /// Use a named OpenAI-compatible API profile from ~/.netrc (login=endpoint, password=key)
    #[arg(long, visible_alias = "generic-api", value_name = "NETRC_NAME", num_args = 0..=1, default_missing_value = "")]
    pub api: Option<String>,

    /// ~/.netrc machine name for --api (default: askai-api)
    #[arg(long, value_name = "NAME")]
    pub netrc_machine: Option<String>,

    /// Override endpoint URL for --api (also ASKAI_API_URL)
    #[arg(long, value_name = "URL")]
    pub endpoint: Option<String>,

    /// Model alias (helium|neon|sol|astra|luna) or full model ID
    #[arg(long, env = "ASKAI_MODEL")]
    pub model: Option<String>,

    /// Zero-bloat stateless single turn (default)
    #[arg(long)]
    pub oneturn: bool,

    /// Resume previous conversation state
    #[arg(long)]
    pub multiturn: bool,

    /// Optional session ID/name for --multiturn
    #[arg(long)]
    pub session: Option<String>,

    /// Return only code or shell command with no explanation
    #[arg(long)]
    pub code_only: bool,

    /// Answer style: concise|code-only|command|one-line|auto
    #[arg(long, env = "ASKAI_RESPONSE")]
    pub response: Option<String>,

    /// Max prose sentences (1..=5, default: 5)
    #[arg(long)]
    pub max_sentences: Option<usize>,

    /// Allow live web search (default: off)
    #[arg(long, conflicts_with = "no_web")]
    pub web: bool,

    /// Explicitly disable web search
    #[arg(long)]
    pub no_web: bool,

    /// Allow read-only access to current working directory
    #[arg(long)]
    pub files: bool,

    /// Allow read-only access to filesystem root
    #[arg(long)]
    pub all_files: bool,

    /// Disable local file tools (default)
    #[arg(long)]
    pub no_files: bool,

    /// Digest only the last N lines of piped stdin (or active tmux pane)
    #[arg(short = 'n', long, value_name = "LINES")]
    pub tail: Option<usize>,

    /// Digest the last N lines of the active tmux pane
    #[arg(long, value_name = "LINES")]
    pub term: Option<usize>,

    /// Take an interactive screenshot (Linux, macOS, Windows)
    #[arg(long, visible_alias = "screenshot")]
    pub shot: bool,

    /// Attach an existing image file
    #[arg(long, value_name = "PATH")]
    pub image: Option<PathBuf>,

    /// Run HTTP server mode for your own terminals
    #[arg(long)]
    pub serve: bool,

    /// Permit direct, unencrypted HTTP on a non-loopback interface (trusted network only)
    #[arg(long, requires = "serve")]
    pub allow_insecure_lan: bool,

    /// Explicitly allow another server-side .netrc API profile (repeatable)
    #[arg(long, requires = "serve", value_name = "NAME")]
    pub allow_api_profile: Vec<String>,

    /// Allow remote provider CLI web and resumed agent modes on a trusted host
    #[arg(long, requires = "serve")]
    pub allow_remote_agent_tools: bool,

    /// Bind address for --serve
    #[arg(long, default_value = "127.0.0.1")]
    pub host: String,

    /// Port for --serve
    #[arg(long, default_value_t = 8765)]
    pub port: u16,

    /// Send query to an askai --serve URL (also ASKAI_SERVER)
    #[arg(long, value_name = "URL", env = "ASKAI_SERVER")]
    pub remote: Option<String>,

    /// Bearer token for --serve / --remote (also ASKAI_TOKEN)
    #[arg(long, env = "ASKAI_TOKEN")]
    pub token: Option<String>,

    /// Append sensitive JSONL I/O trace to PATH (best-effort credential redaction)
    #[arg(long, value_name = "PATH")]
    pub raw_log: Option<PathBuf>,

    /// Hide model and token metadata on stderr
    #[arg(long, conflicts_with_all = ["verbose", "verbosity"])]
    pub quiet: bool,

    /// Show model and token metadata on stderr
    #[arg(short = 'v', long, conflicts_with = "verbosity")]
    pub verbose: bool,

    /// Set verbosity level (0: answer only, 1: model and tokens)
    #[arg(long, value_parser = clap::value_parser!(u8).range(0..=1))]
    pub verbosity: Option<u8>,

    /// Terminal colors (auto|always|never)
    #[arg(long, value_parser = ["auto", "always", "never"])]
    pub color: Option<String>,

    /// Total timeout in seconds (default: 180)
    #[arg(long, value_name = "SECONDS")]
    pub timeout: Option<u64>,

    /// Question or request text
    #[arg(trailing_var_arg = true)]
    pub question: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ColorConfig {
    pub info: String,
    pub code: String,
    pub answer: String,
    pub error: String,
}

impl Default for ColorConfig {
    fn default() -> Self {
        Self {
            info: "purple".into(),
            code: "mustard".into(),
            answer: "default".into(),
            error: "red".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub backend: String,
    pub model: Option<String>,
    pub models: HashMap<String, Option<String>>,
    pub response: String,
    pub max_sentences: usize,
    pub web: bool,
    pub file_access: String,
    pub timeout: u64,
    pub verbosity: u8,
    pub quiet: bool,
    pub color: String,
    pub colors: ColorConfig,
    pub turns: String,
    pub session: Option<String>,
    pub raw_log: Option<String>,
    pub netrc_machine: String,
    pub server_api_profiles: Vec<String>,
    pub server_allow_agent_tools: bool,
    pub os: String,
    pub arch: String,
    pub shell: String,
    pub os_environment_prompt: String,
    pub sticky_prompt: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            backend: "agy".to_string(),
            model: Some("helium".to_string()),
            models: HashMap::new(),
            response: "concise".to_string(),
            max_sentences: 5,
            web: false,
            file_access: "none".to_string(),
            timeout: 180,
            verbosity: 0,
            quiet: false,
            color: "auto".to_string(),
            colors: ColorConfig::default(),
            turns: "oneturn".to_string(),
            session: None,
            raw_log: None,
            netrc_machine: "askai-api".into(),
            server_api_profiles: Vec::new(),
            server_allow_agent_tools: false,
            os: "auto".into(),
            arch: "auto".into(),
            shell: "auto".into(),
            os_environment_prompt: String::new(),
            sticky_prompt: String::new(),
        }
    }
}

impl Settings {
    pub fn default_model_for(&self, backend: &str) -> Option<String> {
        self.models.get(backend).cloned().unwrap_or_else(|| {
            matches!(backend, "agy" | "google").then(|| "helium".into())
        })
    }

    pub fn select_backend(&mut self, backend: &str) {
        if self.backend != backend {
            self.model = self.default_model_for(backend);
            self.backend = backend.to_string();
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvironmentContext {
    pub os: String,
    pub arch: String,
    pub shell: String,
    pub distribution: Option<String>,
}

impl EnvironmentContext {
    pub fn detect(settings: &Settings) -> Self {
        let os = if settings.os == "auto" { env::consts::OS.into() } else { settings.os.clone() };
        let arch = if settings.arch == "auto" { env::consts::ARCH.into() } else { settings.arch.clone() };
        let shell = if settings.shell == "auto" {
            if os.eq_ignore_ascii_case(env::consts::OS) {
                detect_shell()
            } else {
                "unknown".into()
            }
        } else {
            settings.shell.clone()
        };
        let distribution = if cfg!(target_os = "linux") && os.eq_ignore_ascii_case("linux") {
            fs::read_to_string("/etc/os-release").ok().and_then(|text| {
                text.lines().find_map(|line| line.strip_prefix("PRETTY_NAME="))
                    .map(|name| name.trim_matches(['"', '\'']).to_string())
            })
        } else {
            None
        };
        Self { os, arch, shell, distribution }
    }
}

fn detect_shell() -> String {
    #[cfg(target_os = "linux")]
    {
        // SHELL is usually the login shell; the closest shell process reflects
        // the shell that actually launched askai, including nested shells.
        let mut pid = std::process::id();
        for _ in 0..16 {
            let Some(parent) = fs::read_to_string(format!("/proc/{pid}/status")).ok()
                .and_then(|status| {
                    status.lines().find_map(|line| line.strip_prefix("PPid:"))
                        .and_then(|value| value.trim().parse::<u32>().ok())
                })
                .filter(|parent| *parent > 1 && *parent != pid)
            else { break };
            pid = parent;
            if let Ok(name) = fs::read_to_string(format!("/proc/{pid}/comm")) {
                let name = name.trim().trim_start_matches('-');
                if ["bash", "zsh", "fish", "sh", "dash", "ksh", "tcsh", "csh", "pwsh", "nu", "ash", "elvish"].contains(&name) {
                    return name.to_string();
                }
            }
        }
    }
    env::var_os("SHELL")
        .or_else(|| env::var_os("COMSPEC"))
        .and_then(|path| Path::new(&path).file_name().map(|name| name.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "unknown".into())
}

#[derive(Debug, Clone)]
pub struct ImageAttachment {
    pub bytes: Vec<u8>,
    pub mime: String,
}

#[derive(Debug, Clone)]
pub struct RunOptions {
    pub settings: Settings,
    pub environment: EnvironmentContext,
    pub question: String,
    pub netrc_machine: String,
    pub endpoint: Option<String>,
    pub remote_request: bool,
    pub image: Option<ImageAttachment>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TokenUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunMetadata {
    pub model: Option<String>,
    pub model_source: Option<String>,
    pub usage: TokenUsage,
    pub context_tokens: Option<u64>,
}

pub fn user_home_dir() -> Option<PathBuf> {
    env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

pub fn state_dir() -> PathBuf {
    if let Some(xdg) = env::var_os("XDG_STATE_HOME") {
        return PathBuf::from(xdg).join("askai");
    }
    if let Some(home) = user_home_dir() {
        #[cfg(windows)]
        {
            if let Some(local) = env::var_os("LOCALAPPDATA") {
                return PathBuf::from(local).join("askai");
            }
        }
        return home.join(".local").join("state").join("askai");
    }
    env::temp_dir().join("askai-state")
}

fn config_search_path(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = explicit {
        return Some(p.to_path_buf());
    }
    let xdg = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| user_home_dir().map(|h| h.join(".config")));
    if let Some(dir) = xdg {
        let p = dir.join("askai").join("config.json");
        if p.exists() {
            return Some(p);
        }
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(parent) = exe.parent() {
            let p = parent.join("askai.config.json");
            if p.exists() {
                return Some(p);
            }
        }
    }
    None
}

fn load_settings(explicit: Option<&Path>) -> Result<(Settings, Option<String>, HashSet<String>), String> {
    let Some(path) = config_search_path(explicit) else {
        return Ok((Settings::default(), None, HashSet::new()));
    };
    if !path.exists() {
        if explicit.is_some() {
            return Err(format!("cannot read config {}: file not found", path.display()));
        }
        return Ok((Settings::default(), None, HashSet::new()));
    }
    let text = fs::read_to_string(&path)
        .map_err(|e| format!("cannot read config {}: {e}", path.display()))?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|e| format!("invalid config {}: {e}", path.display()))?;
    let fields: HashSet<String> = value.as_object().ok_or("configuration must be a JSON object")?
        .keys().cloned().collect();
    let mut settings: Settings = serde_json::from_value(value)
        .map_err(|e| format!("invalid config {}: {e}", path.display()))?;
    if !fields.contains("model") {
        settings.model = settings.default_model_for(&settings.backend);
    }
    validate_settings(&settings)?;
    Ok((settings, Some(path.to_string_lossy().to_string()), fields))
}

pub fn validate_settings(s: &Settings) -> Result<(), String> {
    if s.backend != "auto" && !BACKENDS.contains(&s.backend.as_str()) {
        return Err(format!("unsupported backend '{}'", s.backend));
    }
    if !["concise", "code-only", "command", "one-line", "auto"].contains(&s.response.as_str()) {
        return Err(format!("unsupported response mode '{}'", s.response));
    }
    if !["none", "cwd", "all"].contains(&s.file_access.as_str()) {
        return Err(format!("unsupported file_access '{}'", s.file_access));
    }
    if !["oneturn", "multiturn"].contains(&s.turns.as_str()) {
        return Err(format!("unsupported turns '{}'", s.turns));
    }
    if s.max_sentences == 0 || s.max_sentences > 5 {
        return Err("max_sentences must be between 1 and 5".into());
    }
    if !(1..=86_400).contains(&s.timeout) {
        return Err("timeout must be between 1 and 86400 seconds".into());
    }
    if s.verbosity > 1 {
        return Err("verbosity must be 0 or 1".into());
    }
    if !["auto", "always", "never"].contains(&s.color.as_str()) {
        return Err(format!("unsupported color mode '{}' (use auto|always|never)", s.color));
    }
    for (name, spec) in [
        ("colors.info", &s.colors.info),
        ("colors.code", &s.colors.code),
        ("colors.answer", &s.colors.answer),
        ("colors.error", &s.colors.error),
    ] {
        if !is_valid_color_spec(spec) {
            return Err(format!("unsupported {name} value '{spec}'"));
        }
    }
    if [&s.os, &s.arch, &s.shell].iter().any(|value| value.trim().is_empty()) {
        return Err("os, arch, and shell must be auto or a non-empty override".into());
    }
    if s.netrc_machine.trim().is_empty() || s.server_api_profiles.iter().any(|name| name.trim().is_empty()) {
        return Err("API profile names must be non-empty".into());
    }
    Ok(())
}

pub fn open_private_file(path: &Path, append: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).append(append);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Open the reparse point itself so a final symlink cannot redirect the write.
        options.custom_flags(0x00200000);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "private file must be a regular file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

pub fn private_directory(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn redact_trace(value: &mut Value, secrets: &[String]) {
    match value {
        Value::Object(fields) => {
            for (key, field) in fields {
                let key = key.to_ascii_lowercase().replace('-', "_");
                if matches!(key.as_str(), "authorization" | "proxy_authorization" | "api_key" | "apikey"
                    | "password" | "secret" | "token" | "access_token" | "refresh_token" | "id_token"
                    | "cookie" | "set_cookie") {
                    *field = Value::String("[REDACTED]".into());
                } else {
                    redact_trace(field, secrets);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                redact_trace(item, secrets);
            }
        }
        Value::String(text) => {
            for secret in secrets {
                *text = text.replace(secret, "[REDACTED]");
            }
            // CLI traces may contain structured JSON inside stdout/stderr strings.
            if text.contains('{') {
                let lines: Vec<String> = text.split('\n').map(|line| {
                    if let Ok(mut parsed) = serde_json::from_str::<Value>(line) {
                        if parsed.is_object() {
                            redact_trace(&mut parsed, secrets);
                            return parsed.to_string();
                        }
                    }
                    line.to_string()
                }).collect();
                *text = lines.join("\n");
            }
        }
        _ => {}
    }
}

pub fn append_raw_log(path: Option<&str>, record: &Value) {
    append_raw_log_with_secrets(path, record, &[]);
}

pub fn append_raw_log_with_secrets(path: Option<&str>, record: &Value, extra_secrets: &[&str]) {
    let Some(p) = path else { return };
    let target = PathBuf::from(p);
    let result = (|| -> io::Result<()> {
        if let Some(parent) = target.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        let mut file = open_private_file(&target, true)?;
        file.lock()?;
        let mut secrets: Vec<String> = [
            "ASKAI_TOKEN", "ASKAI_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY",
            "OPENAI_API_KEY", "ANTHROPIC_API_KEY", "CLAUDE_CODE_OAUTH_TOKEN",
        ].iter().filter_map(|name| env::var(name).ok()).collect();
        secrets.extend(extra_secrets.iter().map(|value| value.to_string()));
        secrets.retain(|value| !value.trim().is_empty());
        secrets.sort_by_key(|value| std::cmp::Reverse(value.len()));
        let mut redacted = record.clone();
        redact_trace(&mut redacted, &secrets);
        writeln!(file, "{}", redacted)
    })();
    if let Err(e) = result {
        eprintln!("askai: unable to write raw log: {e}");
    }
}

fn capture_tmux_lines(count: usize) -> Result<String, String> {
    if env::var_os("TMUX").is_none() {
        return Err("Not inside tmux; pipe output into askai (cmd | askai -n N \"question\").".into());
    }
    let mut command = Command::new("tmux");
    command.args(["capture-pane", "-p", "-S", &format!("-{count}")]);
    let out = backends::run_command_with_timeout(command, None, Duration::from_secs(5))
        .map_err(|e| format!("tmux capture-pane failed: {e}"))?;
    if out.code != 0 {
        return Err(format!("tmux capture-pane failed: {}", out.stderr.trim()));
    }
    let lines: Vec<&str> = out.stdout.lines().collect();
    let start = lines.len().saturating_sub(count);
    let text = lines[start..].join("\n");
    if text.len() > MAX_STDIN_BYTES {
        return Ok(format!("[...truncated...]\n{}", String::from_utf8_lossy(&text.as_bytes()[text.len()-MAX_STDIN_BYTES..])));
    }
    Ok(text)
}

fn collect_context_input(tail: Option<usize>, term: Option<usize>) -> Result<String, String> {
    if let Some(n) = term {
        if n == 0 { return Err("--term must be a positive integer".into()); }
        return capture_tmux_lines(n);
    }
    if tail == Some(0) { return Err("--tail must be a positive integer".into()); }
    if !io::stdin().is_terminal() {
        let mut stdin = io::stdin().lock();
        let mut buffer = [0; 8192];
        let mut bytes = VecDeque::with_capacity(MAX_STDIN_BYTES);
        let mut truncated = false;
        loop {
            let count = stdin.read(&mut buffer).map_err(|e| format!("failed reading stdin: {e}"))?;
            if count == 0 { break; }
            let excess = (bytes.len() + count).saturating_sub(MAX_STDIN_BYTES);
            if excess > 0 {
                bytes.drain(..excess);
                truncated = true;
            }
            bytes.extend(&buffer[..count]);
        }
        let data = String::from_utf8_lossy(bytes.make_contiguous());
        let text = if let Some(n) = tail {
            let lines: Vec<_> = data.lines().collect();
            if n < lines.len() { truncated = false; }
            lines[lines.len().saturating_sub(n)..].join("\n")
        } else {
            data.into_owned()
        };
        return Ok(if truncated { format!("[...truncated...]\n{}", text.trim()) } else { text.trim().to_string() });
    }
    if let Some(n) = tail { return capture_tmux_lines(n); }
    Ok(String::new())
}

fn is_valid_color_spec(spec: &str) -> bool {
    let s = spec.trim().to_ascii_lowercase();
    if matches!(s.as_str(), "" | "default" | "none") {
        return true;
    }
    ansi_color_code(&s).is_some()
}

fn ansi_color_code(spec: &str) -> Option<String> {
    let s = spec.trim().to_ascii_lowercase();
    match s.as_str() {
        "" | "default" | "none" => None,
        "purple" | "violet" => Some("\x1b[38;5;141m".into()),
        "magenta" => Some("\x1b[35m".into()),
        "mustard" | "gold" => Some("\x1b[38;5;178m".into()),
        "yellow" => Some("\x1b[33m".into()),
        "cyan" => Some("\x1b[36m".into()),
        "green" => Some("\x1b[32m".into()),
        "blue" => Some("\x1b[34m".into()),
        "red" => Some("\x1b[31m".into()),
        "white" => Some("\x1b[37m".into()),
        "gray" | "grey" | "muted" => Some("\x1b[90m".into()),
        hex if hex.len() == 7 && hex.starts_with('#') => {
            let r = u8::from_str_radix(&hex[1..3], 16).ok()?;
            let g = u8::from_str_radix(&hex[3..5], 16).ok()?;
            let b = u8::from_str_radix(&hex[5..7], 16).ok()?;
            Some(format!("\x1b[38;2;{r};{g};{b}m"))
        }
        _ => None,
    }
}

fn should_color(mode: &str, is_tty: bool) -> bool {
    match mode {
        "always" => true,
        "never" => false,
        _ => is_tty && env::var_os("NO_COLOR").is_none(),
    }
}

pub fn sanitize_terminal(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let control = if c == '\x1b' { chars.next() } else { Some(c) };
        match (c, control) {
            ('\x1b', Some('[')) | ('\u{009b}', _) => {
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) { break; }
                }
            }
            ('\x1b', Some(']' | 'P' | 'X' | '^' | '_')) | ('\u{0090}' | '\u{0098}' | '\u{009d}' | '\u{009e}' | '\u{009f}', _) => {
                while let Some(next) = chars.next() {
                    if matches!(next, '\x07' | '\u{009c}') { break; }
                    if next == '\x1b' && chars.peek() == Some(&'\\') {
                        chars.next();
                        break;
                    }
                }
            }
            ('\x1b', Some(next)) if (' '..='/').contains(&next) => {
                for next in chars.by_ref() {
                    if !(' '..='/').contains(&next) { break; }
                }
            }
            ('\x1b', _) => {}
            ('\n' | '\t', _) => output.push(c),
            _ if !c.is_control() => output.push(c),
            _ => {}
        }
    }
    output
}

fn paint(text: &str, spec: &str, enabled: bool) -> String {
    let text = sanitize_terminal(text);
    if !enabled { return text; }
    match ansi_color_code(spec) {
        Some(code) => format!("{code}{text}\x1b[0m"),
        None => text,
    }
}

fn capture_screenshot(settings: &Settings) -> Result<ImageAttachment, String> {
    let err_color = should_color(&settings.color, io::stderr().is_terminal());
    #[cfg(target_os = "macos")]
    {
        if io::stderr().is_terminal() {
            eprintln!("{}", paint("Select the screenshot area, or press Esc to cancel.", &settings.colors.info, err_color));
        }
        let screenshot_dir = tempfile::tempdir()
            .map_err(|e| format!("temp screenshot directory failed: {e}"))?;
        let screenshot_path = screenshot_dir.path().join("capture.png");
        let status = Command::new("screencapture")
            .args(["-i", &screenshot_path.to_string_lossy()])
            .status()
            .map_err(|e| format!("screencapture failed: {e}"))?;
        if !status.success() || !screenshot_path.exists() {
            return Err("Screenshot cancelled.".into());
        }
        let bytes = fs::read(&screenshot_path).map_err(|e| format!("failed reading screenshot: {e}"))?;
        if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Err("Screenshot cancelled or produced no PNG data.".into());
        }
        return Ok(ImageAttachment { bytes, mime: "image/png".into() });
    }
    #[cfg(windows)]
    {
        if io::stderr().is_terminal() {
            eprintln!("{}", paint("Select an area using Windows Snipping Tool, or press Esc to cancel.", &settings.colors.info, err_color));
        }
        let screenshot_dir = tempfile::tempdir()
            .map_err(|e| format!("temp screenshot directory failed: {e}"))?;
        let screenshot_path = screenshot_dir.path().join("capture.png");
        let script = r#"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class AskAiScreenSnip {
    [DllImport("user32.dll")] public static extern uint GetClipboardSequenceNumber();
    [DllImport("user32.dll")] public static extern short GetAsyncKeyState(int key);
    [DllImport("user32.dll")] public static extern void keybd_event(byte key, byte scan, uint flags, UIntPtr extra);
    public static void StartSnip() {
        keybd_event(0x5B, 0, 0, UIntPtr.Zero);
        keybd_event(0x10, 0, 0, UIntPtr.Zero);
        keybd_event(0x53, 0, 0, UIntPtr.Zero);
        keybd_event(0x53, 0, 2, UIntPtr.Zero);
        keybd_event(0x10, 0, 2, UIntPtr.Zero);
        keybd_event(0x5B, 0, 2, UIntPtr.Zero);
    }
}
'@
$before = [AskAiScreenSnip]::GetClipboardSequenceNumber()
[AskAiScreenSnip]::GetAsyncKeyState(0x1B) | Out-Null
[AskAiScreenSnip]::StartSnip()
$sawHost = $false
$deadline = [DateTime]::UtcNow.AddSeconds(120)
while ([DateTime]::UtcNow -lt $deadline) {
    if ([AskAiScreenSnip]::GetClipboardSequenceNumber() -ne $before) {
        try {
            $image = [System.Windows.Forms.Clipboard]::GetImage()
            if ($null -ne $image) {
                try { $image.Save($env:ASKAI_SCREENSHOT_PATH, [System.Drawing.Imaging.ImageFormat]::Png) }
                finally { $image.Dispose() }
                exit 0
            }
        } catch [System.Runtime.InteropServices.ExternalException] {
            # The snipping tool may briefly own the clipboard while writing the image.
        }
    }
    if (Get-Process -Name ScreenClippingHost -ErrorAction SilentlyContinue) {
        $sawHost = $true
    } elseif ($sawHost) {
        Start-Sleep -Milliseconds 400
        if ([AskAiScreenSnip]::GetClipboardSequenceNumber() -ne $before) { continue }
        [Console]::Error.WriteLine('Screenshot cancelled.')
        exit 1
    }
    if ([AskAiScreenSnip]::GetAsyncKeyState(0x1B) -ne 0) {
        [Console]::Error.WriteLine('Screenshot cancelled.')
        exit 1
    }
    Start-Sleep -Milliseconds 100
}
[Console]::Error.WriteLine('Screenshot timed out or was cancelled.')
exit 1
"#;
        let out = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-STA", "-Command", script])
            .env("ASKAI_SCREENSHOT_PATH", &screenshot_path)
            .output()
            .map_err(|e| format!("Windows Snipping Tool could not start: {e}"))?;
        if !out.status.success() {
            let detail = String::from_utf8_lossy(&out.stderr);
            return Err(format!("Screenshot capture failed: {}", detail.trim()));
        }
        let bytes = fs::read(&screenshot_path)
            .map_err(|e| format!("failed reading screenshot: {e}"))?;
        if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Err("Screenshot cancelled or produced no PNG data.".into());
        }
        return Ok(ImageAttachment { bytes, mime: "image/png".into() });
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let executable = "flameshot";
        if io::stderr().is_terminal() {
            eprintln!("{}", paint("Select and annotate the screenshot area, then click Accept (✓).", &settings.colors.info, err_color));
        }
        let out = Command::new(executable)
            .args(["gui", "--raw"])
            .output()
            .map_err(|e| format!("{executable} is required for --shot (or pass --image PATH): {e}"))?;
        if !out.status.success() || !out.stdout.starts_with(b"\x89PNG\r\n\x1a\n") {
            let detail = String::from_utf8_lossy(&out.stderr);
            let detail = detail.trim();
            if !detail.is_empty() {
                return Err(format!("Screenshot capture failed: {detail}"));
            }
            return Err("Screenshot cancelled or produced no PNG data. Select an area and click Accept (✓) to send it.".into());
        }
        Ok(ImageAttachment { bytes: out.stdout, mime: "image/png".into() })
    }
}

fn guess_mime(path: &Path) -> String {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => "image/png",
    }
    .to_string()
}

fn load_image(cli: &Cli, settings: &Settings) -> Result<Option<ImageAttachment>, String> {
    let img = if cli.shot {
        Some(capture_screenshot(settings)?)
    } else if let Some(path) = &cli.image {
        let mut bytes = Vec::new();
        File::open(path).and_then(|f| f.take((MAX_IMAGE_BYTES + 1) as u64).read_to_end(&mut bytes))
            .map_err(|e| format!("cannot read image {}: {e}", path.display()))?;
        Some(ImageAttachment { bytes, mime: guess_mime(path) })
    } else {
        None
    };
    if let Some(ref i) = img {
        if i.bytes.len() > MAX_IMAGE_BYTES {
            return Err(format!("Image exceeds {} MB limit.", MAX_IMAGE_BYTES / 1_000_000));
        }
    }
    Ok(img)
}

pub fn clean_answer(raw: &str) -> String {
    let trimmed = raw.trim();
    let unfenced = if trimmed.starts_with("```") && trimmed.ends_with("```") {
        let mut lines: Vec<&str> = trimmed.lines().collect();
        if lines.len() >= 2 {
            lines.remove(0);
            lines.pop();
            lines.join("\n")
        } else {
            trimmed.to_string()
        }
    } else {
        trimmed.to_string()
    };
    unfenced
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('🔵'))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

pub fn validate_answer(raw: &str, settings: &Settings) -> Result<String, String> {
    let answer = clean_answer(&sanitize_terminal(raw));
    if answer.is_empty() || answer.contains("```") {
        return Err("invalid final answer format".into());
    }
    if settings.response == "code-only" {
        return Ok(answer);
    }
    if (settings.response == "command" || settings.response == "one-line")
        && answer.lines().count() != 1
    {
        return Err(format!("expected a single line for '{}' mode", settings.response));
    }
    Ok(answer)
}

pub fn report_metadata(backend: &str, meta: &RunMetadata, settings: &Settings) {
    let model = meta
        .model
        .as_deref()
        .unwrap_or("not reported")
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(160)
        .collect::<String>();
    let source = meta
        .model_source
        .as_deref()
        .map(|s| format!(" ({s})"))
        .unwrap_or_default();
    let fmt_opt = |v: Option<u64>| v.map(|n| n.to_string()).unwrap_or_else(|| "not reported".into());
    let line = format!(
        "backend={backend} | model={model}{source} | input tokens={} | cache read tokens={} | output tokens={} | context tokens (last request)={}",
        fmt_opt(meta.usage.input_tokens),
        fmt_opt(meta.usage.cache_read_tokens),
        fmt_opt(meta.usage.output_tokens),
        fmt_opt(meta.context_tokens)
    );
    let colored = paint(&line, &settings.colors.info, should_color(&settings.color, io::stderr().is_terminal()));
    eprintln!("{colored}\n");
}

fn print_answer(answer: &str, settings: &Settings) {
    let out_color = should_color(&settings.color, io::stdout().is_terminal());
    let spec = if matches!(settings.response.as_str(), "code-only" | "command") {
        &settings.colors.code
    } else {
        &settings.colors.answer
    };
    println!("{}", paint(answer, spec, out_color));
}

fn print_error(msg: &str, settings: &Settings) {
    let err_color = should_color(&settings.color, io::stderr().is_terminal());
    eprintln!("{}", paint(&format!("askai: {msg}"), &settings.colors.error, err_color));
}

pub fn execute_request(opts: &RunOptions) -> Result<(String, RunMetadata), String> {
    let started = Instant::now();
    let timeout = Duration::from_secs(opts.settings.timeout);
    let backend = backends::resolve_backend_name(&opts.settings.backend)?;
    let mut resolved = opts.clone();
    if resolved.settings.backend == "auto" {
        if resolved.settings.model.is_none() {
            resolved.settings.model = resolved.settings.default_model_for(&backend);
        }
        resolved.settings.backend = backend.clone();
    }
    let (raw_answer, meta) = backends::run_backend(&backend, &resolved, timeout, started)?;
    let answer = validate_answer(&raw_answer, &opts.settings)?;
    Ok((answer, meta))
}

pub fn decode_base64_image(b64: &str, mime: Option<&str>) -> Result<ImageAttachment, String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .map_err(|e| format!("invalid base64 image: {e}"))?;
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(format!("Image exceeds {} MB limit.", MAX_IMAGE_BYTES / 1_000_000));
    }
    Ok(ImageAttachment {
        bytes,
        mime: mime.unwrap_or("image/png").to_string(),
    })
}

fn main() -> ExitCode {
    let mut cli = Cli::parse();
    let (mut settings, config_path, mut overrides) = match load_settings(cli.config.as_deref()) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("askai: {}", sanitize_terminal(&e));
            return ExitCode::from(2);
        }
    };

    let piped = if cli.serve || cli.show_config {
        String::new()
    } else {
        match collect_context_input(cli.tail, cli.term) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("askai: {}", sanitize_terminal(&e));
                return ExitCode::from(2);
            }
        }
    };
    let explicit_profile = env::args_os().any(|arg| {
        let text = arg.to_string_lossy();
        text.starts_with("--api=") || text.starts_with("--generic-api=")
    });
    if !cli.serve && !cli.show_config && !explicit_profile && cli.question.is_empty() {
        if let Some(value) = cli.api.as_mut().filter(|value| !value.is_empty()) {
            let has_context = !piped.is_empty() || cli.shot || cli.image.is_some();
            if !has_context || cli.netrc_machine.is_some() || value.contains(char::is_whitespace) {
                cli.question.push(std::mem::take(value));
            }
        }
    }

    let selected_backend = if cli.google {
        Some("google".to_string())
    } else if cli.agy {
        Some("agy".to_string())
    } else if cli.codex {
        Some("codex".to_string())
    } else if cli.claude {
        Some("claude".to_string())
    } else if cli.api.is_some() {
        Some("api".to_string())
    } else {
        cli.backend.clone()
    };
    if let Some(b) = selected_backend {
        overrides.insert("backend".into());
        if settings.backend != b {
            overrides.remove("model");
            settings.select_backend(&b);
        }
    }
    if settings.models.contains_key(&settings.backend) && !overrides.contains("model") {
        overrides.insert("model".into());
    }
    if let Some(name) = cli.api.as_ref().filter(|name| !name.is_empty()).or(cli.netrc_machine.as_ref()) {
        settings.netrc_machine = name.clone();
        overrides.insert("netrc_machine".into());
    }

    if let Some(ref m) = cli.model {
        settings.model = Some(m.clone());
        overrides.insert("model".into());
    }
    if cli.oneturn || cli.multiturn {
        settings.turns = if cli.oneturn { "oneturn" } else { "multiturn" }.into();
        overrides.insert("turns".into());
    }
    if let Some(ref s) = cli.session {
        settings.session = Some(s.clone());
        overrides.insert("session".into());
    }
    if cli.code_only {
        settings.response = "code-only".into();
        overrides.insert("response".into());
    } else if let Some(ref r) = cli.response {
        settings.response = r.clone();
        overrides.insert("response".into());
    }
    if let Some(ms) = cli.max_sentences {
        settings.max_sentences = ms;
        overrides.insert("max_sentences".into());
    }
    if cli.web {
        settings.web = true;
        overrides.insert("web".into());
    } else if cli.no_web {
        settings.web = false;
        overrides.insert("web".into());
    }
    if cli.files {
        settings.file_access = "cwd".into();
    } else if cli.all_files {
        settings.file_access = "all".into();
    } else if cli.no_files {
        settings.file_access = "none".into();
    }
    if let Some(level) = cli.verbosity {
        settings.verbosity = level;
        settings.quiet = level == 0;
    } else if cli.verbose {
        settings.verbosity = 1;
        settings.quiet = false;
    } else if cli.quiet || settings.quiet {
        settings.verbosity = 0;
        settings.quiet = true;
    }
    if let Some(t) = cli.timeout {
        settings.timeout = t;
        overrides.insert("timeout".into());
    }
    if let Some(ref color) = cli.color {
        settings.color = color.clone();
    }
    if let Some(ref rl) = cli.raw_log {
        settings.raw_log = Some(rl.to_string_lossy().to_string());
    }
    settings.server_api_profiles.extend(cli.allow_api_profile.iter().cloned());
    settings.server_allow_agent_tools |= cli.allow_remote_agent_tools;

    if let Err(e) = validate_settings(&settings) {
        eprintln!("askai: {}", sanitize_terminal(&e));
        return ExitCode::from(2);
    }

    let environment = EnvironmentContext::detect(&settings);
    if cli.show_config {
        let out = json!({
            "config_file": config_path,
            "backend": settings.backend,
            "model": settings.model,
            "models": settings.models,
            "response": settings.response,
            "max_sentences": settings.max_sentences,
            "web": settings.web,
            "file_access": settings.file_access,
            "timeout": settings.timeout,
            "verbosity": settings.verbosity,
            "color": settings.color,
            "colors": settings.colors,
            "turns": settings.turns,
            "session": settings.session,
            "raw_log": settings.raw_log,
            "netrc_machine": settings.netrc_machine,
            "server_api_profiles": settings.server_api_profiles,
            "server_allow_agent_tools": settings.server_allow_agent_tools,
            "os": settings.os,
            "arch": settings.arch,
            "shell": settings.shell,
            "os_environment_prompt": settings.os_environment_prompt,
            "sticky_prompt": settings.sticky_prompt,
            "environment": environment,
        });
        println!("{}", serde_json::to_string_pretty(&out).unwrap());
        return ExitCode::SUCCESS;
    }

    if cli.serve {
        let netrc_machine = settings.netrc_machine.clone();
        return match server::serve_http(&cli.host, cli.port, cli.token.as_deref(), settings, netrc_machine, cli.endpoint, cli.allow_insecure_lan) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("askai: {}", sanitize_terminal(&e));
                ExitCode::from(1)
            }
        };
    }

    let image = match load_image(&cli, &settings) {
        Ok(v) => v,
        Err(e) => {
            print_error(&e, &settings);
            return ExitCode::from(2);
        }
    };
    if cli.shot && io::stderr().is_terminal() {
        let err_color = should_color(&settings.color, true);
        eprintln!("{}", paint("Screenshot captured. Analyzing…", &settings.colors.info, err_color));
    }

    let mut question = cli.question.join(" ").trim().to_string();
    if question.is_empty() {
        if !piped.is_empty() {
            question = if settings.response == "code-only" {
                "Provide the fix command for this terminal output.".into()
            } else {
                "Explain or diagnose this terminal output.".into()
            };
        } else if image.is_some() {
            question = if settings.response == "code-only" {
                "Provide the fix command shown in this screenshot.".into()
            } else {
                "Explain what is shown or asked in this screenshot.".into()
            };
        } else {
            eprintln!("askai: request must not be empty");
            return ExitCode::from(2);
        }
    }
    if !piped.is_empty() {
        question = format!("Terminal output:\n{piped}\n\nQuestion:\n{question}");
    }

    let opts = RunOptions {
        settings: settings.clone(),
        environment,
        question,
        netrc_machine: settings.netrc_machine.clone(),
        endpoint: cli.endpoint,
        remote_request: false,
        image,
    };

    if let Some(ref remote_url) = cli.remote {
        return match server::call_remote_server(remote_url, cli.token.as_deref(), &opts, &overrides) {
            Ok((answer, meta, backend)) => {
                if opts.settings.verbosity > 0 {
                    report_metadata(&backend, &meta, &opts.settings);
                }
                print_answer(&answer, &opts.settings);
                ExitCode::SUCCESS
            }
            Err(e) => {
                print_error(&e, &opts.settings);
                ExitCode::from(1)
            }
        };
    }

    match execute_request(&opts) {
        Ok((answer, meta)) => {
            if opts.settings.verbosity > 0 {
                report_metadata(&opts.settings.backend, &meta, &opts.settings);
            }
            print_answer(&answer, &opts.settings);
            ExitCode::SUCCESS
        }
        Err(e) => {
            print_error(&e, &opts.settings);
            if e.contains("Time limit reached") {
                ExitCode::from(124)
            } else if e.contains("CLI is missing") {
                ExitCode::from(127)
            } else {
                ExitCode::from(1)
            }
        }
    }
}
