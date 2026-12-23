<p align="center">
  <img src="docs/assets/hero-banner.png" alt="askai — Ultra-lean cross-platform AI CLI wrapper" width="100%" />
</p>

<p align="center">
  <img src="https://img.shields.io/badge/askai-v0.2.0-orange?style=for-the-badge&logo=rust&logoColor=white" alt="askai version" />
  <img src="https://img.shields.io/badge/Linux%20%7C%20macOS%20%7C%20Windows-native-0078D4?style=for-the-badge&logo=gnubash&logoColor=white" alt="Cross-Platform" />
  <img src="https://img.shields.io/badge/Agy_Helium-~500_input_tokens-7c3aed?style=for-the-badge" alt="Low Token Budget" />
  <img src="https://img.shields.io/badge/Screenshots-Native_--shot-10b981?style=for-the-badge" alt="Native Screenshots" />
  <img src="https://img.shields.io/badge/Personal_Gateway---serve-06b6d4?style=for-the-badge" alt="LAN Server Mode" />
  <a href="https://github.com/TeaCult/askai/actions/workflows/ci.yml"><img src="https://github.com/TeaCult/askai/actions/workflows/ci.yml/badge.svg" alt="Cross-platform CI" /></a>
</p>

<p align="center">
  <b>Single-binary, ultra-lean AI CLI wrapper for fast terminal tasks.</b><br/>
  Bring your existing AI CLI providers (<code>agy</code>, <code>codex</code>, <code>claude</code>) and compatible LLM APIs to Linux, macOS and Windows.<br/>
  Concise one-shot answers, native screenshots, named API conversations and personal LAN access.<br/>
  Lean mode restricts tools by default; returned commands are printed for review.
</p>

<p align="center">
  <a href="#why-askai">Why askai</a> •
  <a href="#quick-start">Quick Start</a> •
  <a href="#see-it-in-action">Showcase</a> •
  <a href="#usage-guide">Usage &amp; Sessions</a> •
  <a href="#core-features--supported-platforms">Features &amp; Platforms</a> •
  <a href="#standalone-installation">Installation</a> •
  <a href="#server-mode-home-lan-gateway">Server Mode</a> •
  <a href="#configuration-configjson">Config</a> •
  <a href="#cli-reference">CLI Reference</a>
</p>

---

## Why `askai`?

Reuse an AI CLI or API you already have configured for quick terminal questions, debugging logs, generating commands, and translating screenshots.

- **One terminal interface:** switch between installed providers or a compatible chat-completions API.
- **Measured lean defaults:** Antigravity Helium Medium used about 500 input tokens on short text questions; the recorded DeepInfra API run used about 145. See [benchmarks](docs/BENCHMARKS.md).
- **Personal gateway:** capture screenshots and terminal context on one device, send the request to your own authenticated host, and preserve the client OS and shell.
- **Controlled tools:** one-shot mode minimizes context and tools by default; optional capabilities depend on the selected provider.

---

## Quick Start

Install an available provider CLI and sign in, or configure a compatible API key as described below. Download a matching binary from [Releases](https://github.com/TeaCult/askai/releases) when available, or build from source with Rust stable and a native linker.

```bash
git clone https://github.com/TeaCult/askai.git
cd askai
cargo install --locked --path .

askai --show-config
askai "what does TCP TIME_WAIT mean?"
askai --verbose --code-only "list listening TCP ports"
```

[Platform-specific installation](docs/INSTALL.md) covers Linux, macOS, and Windows.

---

## See It in Action

The following styled showcases illustrate typical workflows and terminal colors; actual model responses, timing and token counts vary. The [test records](TESTING.md) describe which providers and operating systems were verified.

### Linux — OS Internals Q&A and Code-only Monitoring

<p align="center">
  <img src="docs/assets/demo-linux.png" alt="Illustrative Linux terminal showing a page-cache explanation and code-only monitoring command" width="96%" />
</p>

### macOS — Native `screencapture -i` (`--shot`) for Remote Error Debugging & Instant Translation

<p align="center">
  <img src="docs/assets/demo-macos.png" alt="Illustrative macOS screenshot selection, error diagnosis and Korean message translation" width="96%" />
</p>

### Windows — Home LAN Server Mode Across `agy`, `codex`, `claude`, and External APIs

<p align="center">
  <img src="docs/assets/demo-windows.png" alt="Illustrative Windows PowerShell client using its own Linux gateway across configured providers" width="96%" />
</p>

The host diagram abbreviates setup. For encrypted access over a private LAN, use an SSH tunnel or an optional HTTPS reverse proxy. Direct LAN HTTP requires a bearer token and explicit `--allow-insecure-lan`. Named external API profiles require server approval. Claude is covered by the offline integration suite.

---

## Usage Guide

Put all flags **before** your quoted question.

### Fast One-Shot Q&A & `--code-only`

```bash
# Default: Antigravity Helium Medium, aiming for up to five sentences, clean piped stdout
askai "How do Linux page cache and OOM killer interact?"

# Show backend, model, and token telemetry on stderr
askai --verbose "explain TCP TIME_WAIT"

# Bare command or code snippet only (zero prose; printed for manual review)
askai --code-only "top 5 Linux processes by RSS and oom_score"
```

### Multi-Backend Switching & Opt-In Tools

```bash
# Subscription CLIs (agy, codex, claude) and direct APIs (google, --api <netrc>)
askai --agy --model neon "compare Arc<Mutex<T>> vs RwLock<T>"
askai --codex --model sol "which OS am I running?"
askai --claude --model sonnet "explain Rust lifetimes briefly"
askai --google --model flash "convert epoch 1735689600 to UTC"
askai --api deepinfra --model deepseek-ai/DeepSeek-V4.1-Flash-1214 "reply with 42"

# Request provider-specific web search or file tools as needed
askai --agy --web "What is the latest Linux 6.12 LTS point release?"
askai --agy --files "what crate name is in Cargo.toml?"
```

### Piping Logs, `tmux`, Images & Interactive `--shot`

```bash
# Pipe command output or local files (slice last N lines with -n / --tail)
journalctl -u nginx -n 100 | askai -n 30 "why did nginx fail?"
cat Cargo.toml | askai "summarize dependencies"

# Capture last N lines of the active tmux pane (Linux / macOS)
askai --term 50 "explain the last error"

# Attach an existing image file
askai --verbose --image tests/fixtures/shapes.png "describe the shapes and colors"

# Interactive OS-native screenshot (Esc cancels; click X on Windows Snipping Tool)
askai --verbose --shot "explain this error"
askai --shot "translate this message to English"
```

### Named Multi-Turn API Sessions (`s1`, `s2` & Restore)

Use `--multiturn --session <name>` to maintain **separate, named conversation threads** (`s1`, `s2`, `net`, `sql`, etc.) and jump back into any of them later with independent local history files:

```bash
# Start session s1 (e.g. debugging a Linux networking / TLS issue)
askai --api deepinfra --model deepseek-ai/DeepSeek-V4.1-Flash-1214 \
  --multiturn --session s1 "I have nginx returning 502 behind a TLS proxy on port 8443."

# Start an independent session s2
askai --api deepinfra --model deepseek-ai/DeepSeek-V4.1-Flash-1214 \
  --multiturn --session s2 "Design a Postgres index for (tenant_id, created_at DESC)."

# Follow up inside s2
askai --api deepinfra --model deepseek-ai/DeepSeek-V4.1-Flash-1214 \
  --multiturn --session s2 --code-only "write the CREATE INDEX CONCURRENTLY statement"

# Restore session s1 later; its persisted history is loaded from disk
askai --api deepinfra --model deepseek-ai/DeepSeek-V4.1-Flash-1214 \
  --multiturn --session s1 "Which nginx directives should I check first for that 8443 proxy?"
```

- **Where sessions persist:** API histories are stored under `~/.local/state/askai/sessions-v2/` on Linux/macOS (`%LOCALAPPDATA%\askai\sessions-v2\` on Windows), or under `$XDG_STATE_HOME/askai/sessions-v2/` when set. Separate UTF-8-encoded backend, profile and session identities prevent filename collisions, and updates are locked and atomic. Older JSON sessions are imported on first use; see [session notes](docs/ADVANCED.md#session-storage).
- **Subscription CLI resume (`--agy`, `--codex`, `--claude`):** Passing `--multiturn` resumes the backend's latest conversation (`--continue` / `resume --last`), or pass `--multiturn --session <id>` to restore a specific backend conversation ID:

```bash
# Continue the latest subscription conversation (with optional --web)
askai --agy --multiturn --web "now check the changelog for that release"
askai --codex --model sol --multiturn "give me a one-line fix for the previous answer"
askai --claude --multiturn --session <session-id> "summarize what we decided"
```

### Raw Trace Logging

```bash
# Append a sensitive JSONL request/response trace (best-effort credential redaction)
umask 077
mkdir -p ~/.config/askai
askai --api deepinfra --model deepseek-ai/DeepSeek-V4.1-Flash-1214 --raw-log ~/.config/askai/trace.jsonl "say OK"
```

Trace files may contain prompts, answers, screenshots and provider output. Treat them as private; known credentials are removed on a best-effort basis.

---

## Core Features & Supported Platforms

| Area | What `askai` Does |
| :--- | :--- |
| **Ultra-Lean Binary** | Single stripped Rust application; installed provider CLIs are required for subscription backends. The direct API backend has no interpreter dependency. |
| **Low-Token Default** | Defaults to Antigravity (`--agy`) + `helium` (`gemini-helium-medium`) in stateless `--oneturn` mode (about 500 measured input tokens for short Agy Helium questions) with quiet, pipe-friendly stdout (`verbosity: 0`). |
| **Multi-Backend Routing** | Switch between `--agy` (default), `--codex`, `--claude` (`--claudecode`), `--google` (`--gemini`), and `--api <netrc-name>` (DeepInfra or a compatible chat-completions endpoint). |
| **Zero-Bloat Isolation** | Lean one-shot calls use temporary working directories and backend-specific settings to reduce unrelated context. |
| **Native Cross-Platform `--shot`** | `flameshot gui --raw` on Linux, native `screencapture -i` on macOS, and built-in Windows Snipping Tool (`Win+Shift+S` + fresh clipboard polling + instant `Esc`/`X` cancel) on Windows. |
| **Environment Awareness** | Auto-detects OS, architecture, and shell (including Linux parent-process shell and `/etc/os-release`), forwarding client platform metadata even in `--remote` LAN server mode. |
| **Step-by-Step Safety** | Returned commands are printed for review. Lean Agy and Claude restrict tools; Codex requests a read-only sandbox and disables shell tools by default. Optional tool modes have provider-dependent permissions. The gateway requires authentication for LAN connections. |

### Supported Platforms

| Capability | Linux | macOS | Windows |
| :--- | :--- | :--- | :--- |
| Core Rust CLI and mocked API/gateway tests | Native x86-64 verified | Native x86-64 verified | Native x86-64 verified |
| Subscription CLIs | Installed provider required | Installed provider required | Installed provider required |
| Lean one-shot and image attachment | Supported by compatible provider | Supported by compatible provider | Supported by compatible provider |
| Piping `stdin` & `-n` / `--tail N` | Supported | Supported | Supported |
| `--term N` (terminal pane capture) | `tmux` | `tmux` | Pipe terminal output |
| `--shot` (interactive screenshot) | `flameshot gui --raw` | Native `screencapture -i` | Native Windows Snipping Tool |

The December 22, 2026 records cover AlmaLinux 8, macOS Sonoma and Windows 10 on x86-64, including live remote Agy, Codex and DeepInfra calls. Claude is covered by mock tests; the new CI builds separately on its listed runner architectures.

---

## Standalone Installation

Prebuilt archives and SHA-256 checksums are produced by [cross-platform CI](https://github.com/TeaCult/askai/actions/workflows/ci.yml) and attached to releases when available.

| Platform | Build prerequisites | Optional tools |
| :--- | :--- | :--- |
| Linux | Rust stable, GCC or Clang | Flameshot, tmux |
| macOS | Rust stable, Xcode Command Line Tools | tmux; grant screen-recording access for `--shot` |
| Windows | Rust stable, Visual Studio Build Tools with MSVC C++ workload | Built-in Snipping Tool |

From a cloned checkout, run `cargo test --locked`, then `cargo install --locked --path .`. The [full installation guide](docs/INSTALL.md) includes PATH setup and native platform commands.

---

## Authentication & Backends (Standalone Mode)

### Subscription CLIs (`agy`, `codex`, `claude`)

Install and sign in to the provider CLI you want to use. One-shot requests use backend-specific lean working directories and settings; provider credentials and service terms remain applicable.

- **`--agy` (default):** Antigravity CLI subscription (lean text + native ACP multimodal `--image` / `--shot`).
- **`--codex`:** OpenAI Codex CLI subscription (`--model sol`, `astra`, `luna`, or any model ID).
- **`--claude` (`--claudecode`):** Claude Code CLI subscription (`--model sonnet`, `opus`, etc.).

### Direct APIs via `~/.netrc` (Google Gemini, DeepInfra, OpenAI-Compatible)

Store API endpoints and keys in `~/.netrc` on Linux/macOS (`chmod 600 ~/.netrc`) or `%USERPROFILE%\_netrc` (fallback `%USERPROFILE%\.netrc`) on Windows:

```netrc
# Google Gemini OpenAI-compatible API (--google / --gemini)
machine generativelanguage.googleapis.com
  password YOUR_GEMINI_API_KEY

# Named OpenAI-compatible profile: askai --api deepinfra --model <id> "..."
machine deepinfra
  login https://api.deepinfra.com/v1/openai
  password YOUR_DEEPINFRA_API_KEY

# Default --api profile (when --api is passed without a profile name)
machine askai-api
  login https://api.deepinfra.com/v1/openai
  password YOUR_DEEPINFRA_API_KEY
```

- `login` stores the OpenAI-compatible base URL (with or without `/chat/completions`); `password` stores the API key.
- Use `--api=NAME` or `--netrc-machine NAME` to select a profile unambiguously when asking about piped text or an image. A bare `--api "question"` selects the default profile for a text-only request.
- Override a standalone endpoint using `--endpoint URL` or `ASKAI_API_URL`; Google also supports `GEMINI_API_KEY` / `GOOGLE_API_KEY`, and the default generic profile supports `ASKAI_API_KEY`.
- Configure named API profiles on the server and approve each one explicitly for remote use.
- Connection authorization headers are omitted from traces and known credential values are redacted on a best-effort basis. Keep raw traces private.

---

## Server Mode (Home LAN Gateway)

Keep your AI CLI providers and API keys on **one trusted host** and query it from your own Linux, macOS and Windows devices. Server mode is designed for secure, private LAN use by a single trusted operator, subject to each provider's plan and usage terms. Bind to loopback and use an encrypted SSH tunnel (recommended) or an optional HTTPS reverse proxy for network access. Keep the gateway on your private network and use a bearer token for either option.

```mermaid
flowchart LR
    subgraph Clients["Your Terminals (No Local Provider Keys)"]
        L["Linux Terminal<br/>stdin · tmux · flameshot"]
        M["macOS Terminal<br/>zsh · screencapture -i"]
        W["Windows PowerShell / CMD<br/>Native Snipping Tool"]
    end

    subgraph Host["Trusted Host — askai --serve :8765"]
        S["HTTP /ask + /health<br/>Bearer Authentication"]
        B1["agy (Antigravity ACP)"]
        B2["codex / claude CLIs"]
        B3["Google / DeepInfra / --api (.netrc)"]
        S --> B1
        S --> B2
        S --> B3
    end

    L -- "POST /ask + OS/shell + image_b64" --> S
    M -- "POST /ask + OS/shell + image_b64" --> S
    W -- "POST /ask + OS/shell + image_b64" --> S
```

> **Local files in Server Mode:** The server forces `file_access = "none"` and receives only the client-provided request, platform metadata and attachments. Provider tools operate on the host under their own permission model. To ask about a local file from Windows, macOS, or any remote machine, pipe it over `stdin` (read on the client and sent in the request, up to 100 KB):
>
> ```powershell
> # Windows PowerShell
> Get-Content .\error.log | askai -n 50 "what caused this crash?"
> ```
>
> ```bash
> # Linux / macOS
> cat Cargo.toml | askai "what crate and dependencies are defined here?"
> ```

### 1. Start the Server

```bash
# Generate a private bearer token (on the host)
umask 077
mkdir -p ~/.config/askai
openssl rand -hex 32 > ~/.config/askai/server-token
export ASKAI_TOKEN="$(cat ~/.config/askai/server-token)"

# Loopback + encrypted SSH tunnel; approve any named API profiles you use
askai --serve --host 127.0.0.1 --port 8765 --allow-api-profile deepinfra
```

On a trusted, isolated LAN, direct HTTP is available with an explicit opt-in and a token. The bearer token, prompts and responses travel unencrypted over direct HTTP:

```bash
askai --serve --host 0.0.0.0 --port 8765 --allow-insecure-lan --allow-api-profile deepinfra
```

Clients inherit the host backend, model, profile and timeout unless they explicitly override them. The default API profile is approved automatically; add additional profiles with repeatable `--allow-api-profile NAME` or `server_api_profiles` in the host configuration. Remote endpoint overrides are rejected, even for authenticated callers. Remote Antigravity, Codex and Claude web and resumed agent modes require the additional server opt-in `--allow-remote-agent-tools`; enable it only on a dedicated trusted host.

### 2. Persistent Linux `systemd --user` Service

<details>
<summary><b>Click to expand complete <code>systemd --user</code> setup (works on headless Linux &amp; VMs)</b></summary>

1. Create `~/.local/bin/askai-server-start` (`chmod 700`):

```bash
#!/usr/bin/env bash
set -euo pipefail
export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$PATH"
export ASKAI_TOKEN="$(tr -d '\r\n' < "$HOME/.config/askai/server-token")"
exec askai --serve --host 127.0.0.1 --port 8765 --allow-api-profile deepinfra
```

2. Create `~/.config/systemd/user/askai-server.service`:

```ini
[Unit]
Description=AskAI LAN Provider Server
After=network-online.target

[Service]
Type=simple
ExecStart=/usr/bin/dbus-run-session -- %h/.local/bin/askai-server-start
Restart=on-failure
RestartSec=3

[Install]
WantedBy=default.target
```

*(On an interactive desktop session with an existing keyring, you can invoke `%h/.local/bin/askai-server-start` directly.)*

3. Enable lingering, start, and verify:

```bash
sudo loginctl enable-linger "$USER"
systemctl --user daemon-reload
systemctl --user enable --now askai-server.service
systemctl --user status askai-server.service
curl -fsS http://127.0.0.1:8765/health
```

</details>

### 3. Connect Clients (Linux, macOS, Windows)

**Linux (`~/.bashrc`) or macOS (`~/.zshrc`):**

```bash
export PATH="$HOME/.local/bin:$PATH"
export ASKAI_SERVER="http://127.0.0.1:18765"  # through the SSH tunnel below
[ -r "$HOME/.config/askai/server-token" ] && export ASKAI_TOKEN="$(cat "$HOME/.config/askai/server-token")"
```

**Windows PowerShell (session variables, through the SSH tunnel below):**

```powershell
$env:ASKAI_SERVER = "http://127.0.0.1:18765"
$env:ASKAI_TOKEN = Get-Content "$env:USERPROFILE\.config\askai\server-token"
```

**Windows Command Prompt:**

```bat
set "ASKAI_SERVER=http://127.0.0.1:18765"
set /p ASKAI_TOKEN=<"%USERPROFILE%\.config\askai\server-token"
```

For optional HTTPS, set `ASKAI_SERVER` to the HTTPS proxy URL and use the same bearer token. See the [optional HTTPS setup](docs/ADVANCED.md#optional-https-reverse-proxy) for certificates and proxy configuration. For explicitly enabled direct LAN HTTP, set `ASKAI_SERVER` to `http://<host-ip>:8765` on the client.

### 4. Secure SSH Tunnel & HTTP API

```bash
# Terminal 1: forward remote server privately
ssh -N -o ExitOnForwardFailure=yes -L 127.0.0.1:18765:127.0.0.1:8765 user@<server-host>

# Terminal 2: query through localhost tunnel
ASKAI_TOKEN="$(cat ~/.config/askai/server-token)" \
  askai --remote http://127.0.0.1:18765 --verbose "Reply with OK."
```

| Endpoint | Auth | Description |
| :--- | :--- | :--- |
| `GET /health` | None | Returns `200 OK` with `{"ok": true}` |
| `POST /ask` | `Authorization: Bearer <token>` | Bearer auth when configured (`401` on mismatch; required for non-loopback binding). JSON body up to 20 MB (`question`, optional `backend`, `model`, `response`, `turns`, `session`, `max_sentences`, `timeout`, `web`, approved `netrc_machine`, `image_b64`, `image_mime`, `environment`, `os_environment_prompt`, `sticky_prompt`). Returns `{"answer": "...", "metadata": {...}, "backend": "..."}`. Unauthorized profiles or endpoint overrides return 403. |

---

## Configuration (`config.json`)

Inspect resolved defaults and detected OS/shell at any time with `askai --show-config`.

Search order: explicit `--config PATH` / `ASKAI_CONFIG`, then `$XDG_CONFIG_HOME/askai/config.json` (or `~/.config/askai/config.json` when unset), then `askai.config.json` beside the executable.

```json
{
  "backend": "agy",
  "model": "helium",
  "models": {
    "codex": "sol",
    "api": "deepseek-ai/DeepSeek-V4.1-Flash-1214"
  },
  "response": "concise",
  "max_sentences": 5,
  "web": false,
  "file_access": "none",
  "timeout": 180,
  "verbosity": 0,
  "color": "auto",
  "colors": {
    "info": "purple",
    "code": "mustard",
    "answer": "default",
    "error": "red"
  },
  "turns": "oneturn",
  "session": null,
  "raw_log": null,
  "netrc_machine": "askai-api",
  "server_api_profiles": [],
  "server_allow_agent_tools": false,
  "os": "auto",
  "arch": "auto",
  "shell": "auto",
  "os_environment_prompt": "",
  "sticky_prompt": ""
}
```

- Set `"verbosity": 1` to always print model/token telemetry to `stderr`. Color mode `auto` keeps piped output free of ANSI escapes; choose `always`, `never`, or customize the palette.
- Override `"os"`, `"arch"`, or `"shell"` (e.g. `"os": "windows"`, `"shell": "pwsh"`) when targeting another machine, or use `"os_environment_prompt"` and `"sticky_prompt"` for persistent instructions.
- Multi-turn API history lives below the `sessions-v2` directory for the selected state root; see [advanced configuration](docs/ADVANCED.md).

---

## CLI Reference

<details>
<summary><b>Click to expand all CLI flags and environment variables</b></summary>

| Flag | Env Var | Default | Description |
| :--- | :--- | :--- | :--- |
| `--agy` / `--codex` / `--claude` / `--google` / `--api [NAME]` | `ASKAI_BACKEND` | `agy` | Select backend (`--source` / `--backend` / `--tool` / `--agent` also supported) |
| `--model <ALIAS\|ID>` | `ASKAI_MODEL` | `helium` | Alias (`helium`, `neon`, `flash`, `lite`, `sol`, `astra`, `luna`) or full model ID |
| `--netrc-machine <NAME>` | — | `askai-api` | Explicit `~/.netrc` machine name for `--api` |
| `--endpoint <URL>` | `ASKAI_API_URL` | from `.netrc` | Override a standalone or server-owned API endpoint |
| `--oneturn` / `--multiturn` | — | `--oneturn` | Stateless single turn vs. persisted session history |
| `--session <NAME>` | — | default | API session name or provider conversation ID for `--multiturn` |
| `--code-only` | — | off | Request bare code or a command without prose |
| `--response <STYLE>` | `ASKAI_RESPONSE` | `concise` | `concise`, `code-only`, `command`, `one-line`, or `auto` |
| `--max-sentences <1..=5>` | — | `5` | Requested sentence limit in concise mode |
| `--web` / `--no-web` | — | off | Enable/disable live web search tools |
| `--files` / `--all-files` / `--no-files` | — | off | Request CWD/root file tools or disable file tools; provider permissions apply |
| `-n` / `--tail <N>` | — | all | Keep only the last `N` lines of piped `stdin` (or tmux pane) |
| `--term <N>` | — | off | Capture last `N` lines of the active `tmux` pane |
| `--shot` (`--screenshot`) | — | off | Interactive OS-native screenshot capture & attach |
| `--image <PATH>` | — | none | Attach an existing local image file (up to 15 MB) |
| `--serve` | — | off | Start personal HTTP gateway |
| `--allow-insecure-lan` | — | off | Explicitly enable unencrypted HTTP on a trusted, isolated LAN (requires token) |
| `--allow-api-profile NAME` | — | default profile | Authorize an additional server API profile (repeatable) |
| `--allow-remote-agent-tools` | — | off | Allow remote provider CLI web and resumed agent modes |
| `--host <ADDR>` / `--port <PORT>` | — | `127.0.0.1:8765` | Bind host and port for `--serve` |
| `--remote <URL>` | `ASKAI_SERVER` | none | Send query to a running `askai --serve` instance |
| `--token <SECRET>` | `ASKAI_TOKEN` | none | Bearer auth token for `--serve` and `--remote` |
| `-v` / `--verbose` / `--quiet` / `--verbosity <0\|1>` | — | `0` | Control `stderr` model/token telemetry |
| `--color <auto\|always\|never>` | — | auto | Override terminal colors for this invocation |
| `--raw-log <PATH>` | — | none | Append sensitive JSONL trace with best-effort credential redaction |
| `--config <PATH>` / `--show-config` | `ASKAI_CONFIG` | auto | Use custom JSON config or print resolved config |
| `--timeout <SECONDS>` | — | `180` | Total request timeout in seconds (remote calls inherit host limit by default) |

</details>

---

## Testing & Cross-Platform Benchmarks

```bash
# Offline end-to-end suite (all platforms)
cargo test --locked --test e2e

# Live token-budget tests (requires configured subscriptions / ~/.netrc)
cargo test --locked --test e2e -- --ignored --nocapture
```

Historical measurements from December 22, 2026 across native x86-64 builds (offline tests + live remote queries against a Linux `askai --serve` host; Claude Code CLI integration is covered by offline mock E2E tests):

| Platform | Native Offline Tests | Agy Text Input | Agy Image Input | Live `--shot` Input | Codex Input | DeepInfra Input |
| :--- | :--- | ---: | ---: | ---: | ---: | ---: |
| **AlmaLinux 8 (Linux)** | 12 passed | 504 | 1,711 | n/a (headless) | 3,652 | 156 |
| **Windows 10 (MSVC)** | 10 passed | 502 | 1,706 | 1,732 | 3,646 | 144 |
| **macOS Sonoma 14.8.9** | 12 passed | 500 | 1,701 | 1,723 | 3,647 | 145 |

See [TESTING.md](TESTING.md) for test commands, [BENCHMARKS.md](docs/BENCHMARKS.md) for reproducible measurements and [ADVANCED.md](docs/ADVANCED.md) for security, logging and session details.

The root Python `askai` script, `askai.sh` wrapper and `test_askai.py` are retained for legacy use; the Rust binary is the current supported implementation. This repository is licensed under [MIT](LICENSE). Report vulnerabilities according to [SECURITY.md](SECURITY.md).
