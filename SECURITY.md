# Security policy

Please report suspected vulnerabilities privately through the repository's Security tab when private vulnerability reporting is available. Otherwise contact the repository owner privately through GitHub before posting reproduction details, credentials, or personal information.

The current supported implementation is the Rust CLI. The personal gateway is intended for secure, private LAN use by one trusted operator and their own devices. Configure a bearer token, bind to loopback and use an [SSH tunnel or optional HTTPS reverse proxy](docs/ADVANCED.md#secure-lan-transport) for encrypted network access. Keep the bearer token and upstream API keys private. Direct LAN HTTP is an explicit opt-in for trusted, isolated networks and sends the bearer token, prompts and responses unencrypted.

The gateway authorizes API profiles on the host and rejects client-provided endpoint overrides. Its bearer token grants access to configured providers and shared conversation state. Remote provider CLI web and resumed agent tools require a host opt-in. Provider permissions and sandbox behavior depend on the installed CLI version. The wrapper strips terminal escape sequences from rendered answers and diagnostics. Run the host under a dedicated account or isolated environment when additional protection is needed.

Raw logs, screenshots, piped text, and saved conversations may contain sensitive content. Use private storage and review these files before sharing them.

Include the affected version, platform, backend, reproduction steps and expected behavior in a private report. Remove real keys and private data from reproduction material.

## Dependency security checks

Maintainers can run [Cargo Audit](https://github.com/rustsec/rustsec/tree/main/cargo-audit) against the locked Rust dependencies from the repository root:

```bash
cargo install cargo-audit --locked
cargo audit
```

Cargo Audit compares the lockfile with the RustSec advisory database. Review any vulnerability or maintenance warning before release and rerun the check after dependency changes.

To check a clean publication repository, run `python3 scripts/scan_public.py --all-refs --ocr` with Tesseract installed. The check covers files, OCR text, commit messages, author and tag metadata. Keep sensitive historical refs in a private repository.
