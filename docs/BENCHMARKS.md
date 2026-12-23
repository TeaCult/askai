# Benchmarks

Compare provider calls with a fixed short text prompt using the current release binary. The benchmark script reports measured wall time and actual input token telemetry. Different providers can count cached tokens and context differently.

```bash
cargo build --locked --release
python3 scripts/benchmark.py --binary target/release/askai --repeats 3
```

On Windows, specify `target/release/askai.exe`. Use `--provider agy`, `--provider codex` or `--provider deepinfra` to run a subset. The benchmark prints aggregate timing, token counts, binary file size and failures. Credentials and verbose provider responses stay out of the report.

Live tests in `tests/e2e.rs` separately enforce generous regression budgets. A measurement is a result for one model, request, provider version and machine.

## Historical short-request token comparison

December 22, 2026, recorded on native x86-64 Linux, macOS and Windows clients talking to one provider host.

| Provider | Recorded short-text input tokens | Live test budget |
| --- | ---: | ---: |
| Antigravity Helium Medium | 500–504 | 1,200 |
| Codex Sol | 3,646–3,652 | 5,000 |
| DeepInfra Flash | 144–156 | 600 |
| Antigravity small image | 1,701–1,711 | 3,500 |

DeepInfra's earlier separate recorded follow-up used about 200 tokens with a budget of 800. Image costs depend on the selected image and dimensions. Claude's offline integration checks are excluded from live comparisons.

## Staging smoke benchmark — December 23, 2026

Initial staging release on Linux x86-64, measured binary size 2,624,816 bytes. One measured successful call per provider using the script's fixed short prompt; timings include the provider request and CLI startup.

| Provider | Wall time | Reported input tokens |
| --- | ---: | ---: |
| Antigravity Helium Medium | 4.19 s | 520 |
| Codex Sol | 3.94 s | 3,644 |
| DeepInfra Flash | 0.96 s | 147 |

In the separate live regression suite, Agy text and image used 500 and 1,712 input tokens, Codex used 3,641, and DeepInfra's first and follow-up turns used 145 and 194. All four budget tests passed. Use the repeated benchmark command above for a longer comparison.
