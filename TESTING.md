# AskAI testing

## Offline suite

From the repository root, with Rust stable and the native platform linker:

```bash
cargo test --locked
cargo build --locked --release
```

The tests cover configuration, output colors and pipe safety, API selection, provider mocks, platform metadata, multimodal requests, screenshot launch/cancel paths, LAN authentication, authorized profiles, rejected endpoint overrides, token telemetry, session migration/concurrency and protected trace logging.

The [GitHub Actions workflow](.github/workflows/ci.yml) runs native tests and creates checksummed release archives on Linux, Windows and both Intel and Apple Silicon macOS. Offline screenshot tests use platform-specific mock capture commands so CI does not need an interactive desktop.

## Live provider checks

Sign in to the provider CLIs or configure the API profiles in your private credential store. No live credentials are required by CI. Run the optional checks from the repository root:

```bash
cargo test --locked --test e2e -- --ignored --nocapture --test-threads=1
python3 scripts/benchmark.py --binary target/release/askai --repeats 3
```

Live tests use fixed short prompts and the small image fixture. They consume provider requests. Select only the configured backend if needed. See [benchmarks](docs/BENCHMARKS.md) for methodology and historical measurements.

## Manual native screenshot checks

- Linux: select and accept a region in Flameshot, then cancel without sending a request.
- macOS: use native `screencapture -i`, grant screen-recording permission and test Esc cancellation.
- Windows: use native Snipping Tool. Test a fresh clipboard image, Esc and toolbar-close cancellation, and confirm a previous clipboard image is rejected.

```bash
askai --verbose --image tests/fixtures/shapes.png "describe the shapes and colors"
askai --verbose --shot "explain this error"
```

## Manual gateway checks

Start a host with a private token and the API profile you want to expose:

```bash
umask 077
mkdir -p ~/.config/askai
openssl rand -hex 32 > ~/.config/askai/server-token
export ASKAI_TOKEN="$(cat ~/.config/askai/server-token)"
askai --serve --host 127.0.0.1 --port 8765 --allow-api-profile deepinfra
```

On your client, open an SSH tunnel to the host and set the same privately shared token.

```bash
ssh -N -L 127.0.0.1:18765:127.0.0.1:8765 user@<server-host>
# In another terminal, with ASKAI_TOKEN set privately.
export ASKAI_SERVER=http://127.0.0.1:18765
askai --agy --verbose "Reply with OK."
askai --codex --model sol --verbose "Which operating system am I running on?"
askai --api deepinfra --model deepseek-ai/DeepSeek-V4.1-Flash-1214 --verbose "Reply with 42."
```

Use the installed askai executable on Windows or macOS with the same server URL and token. Verify that an invalid token returns 401, an unapproved profile returns 403, and the provider sees the client OS/shell metadata. Direct trusted LAN HTTP requires `--allow-insecure-lan` and a token on the host.

## Local workflow checks

```bash
askai --show-config
askai --verbose "what does ss -tulpn do"
askai --code-only "list listening TCP ports"
printf 'ok 1\nok 2\nERROR: permission denied\n' | askai -n 2 "what failed?"
askai --agy --files "what crate name is in Cargo.toml?"
askai --codex --model sol --web "what is the latest stable Rust version?"
```

Confirm that regular prompts produce clean stdout and `--verbose` sends telemetry to stderr. Provider tool capabilities vary.

For API conversation persistence, start two distinct named sessions with the same profile and follow up in each, including parallel calls to one session. For diagnostic logging, run a harmless query using `--raw-log` and inspect the JSONL locally. Trace contents and history may be private.

## Historical native test record

December 22, 2026, before the gateway hardening in this release.

| Native client | Offline tests | Agy text | Agy image | Interactive shot | Codex | DeepInfra |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| AlmaLinux 8 x86-64 | 12 passed | 504 | 1,711 | headless | 3,652 | 156 |
| Windows 10 x86-64 | 10 passed | 502 | 1,706 | 1,732 | 3,646 | 144 |
| macOS Sonoma 14.8.9 x86-64 | 12 passed | 500 | 1,701 | 1,723 | 3,647 | 145 |

Native remote requests used one Linux host with Agy, Codex and DeepInfra. HTTP 401 rejection was recorded. Windows Snipping Tool capture and both cancellation methods were manually verified, and the macOS native capture and Esc cancellation were manually verified. Claude is covered by mocked integration tests. Live Claude access was not part of these measurements.

## Gateway hardening verification — December 23, 2026

On Linux x86-64, the initial gateway-hardening suite passed 18 offline integration tests, including gateway and session regressions. All four opt-in live token-budget tests passed using configured Agy, Codex and DeepInfra providers. The release build succeeded. The retained Python launcher passed all 36 compatibility tests after its formerly stale mock fixtures were corrected, plus four targeted legacy security tests at that point. Linux CI runs both suites.

Live opt-in tool checks also returned the crate name through Agy and Codex file inspection, and Agy returned an official Rust release link using web mode. Codex file inspection was verified with its native read-only sandbox outside the restrictive nested test environment.

The regression suite also checks inherited host defaults, named API parsing, per-backend model defaults, remote provider tool authorization, terminal escape stripping, bounded non-UTF-8 stdin, credential permissions, symlink-safe diagnostics and provider descendant timeout cleanup. The publication check scans a clean Git snapshot with OCR and RustSec advisory scanning.

On Linux, the final hardening regression suite passed 26 Rust offline tests and all 42 legacy tests. Four live Agy, Codex and DeepInfra budget tests passed. Clippy completed with warnings denied, and Cargo Audit checked 121 locked packages with zero advisory findings. Claude image permissions have mock coverage and require a compatible installed Claude CLI for a live check.
