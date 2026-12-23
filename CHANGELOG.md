# Changelog

## 0.2.0

- Explicit authorization of server-side API profiles and rejection of remote endpoint overrides.
- Authentication and opt-in required for direct non-loopback HTTP, with documented encrypted deployment options.
- Bounded gateway connections, HTTP headers and body deadlines, provider output limits and request timeout validation.
- Host-default inheritance, per-backend model selection and unambiguous API profile selection.
- Terminal escape sanitization, bounded piped input and provider process-tree cleanup.
- Host opt-in for remote provider CLI tools, restricted Claude image reads, and owner-only netrc permissions.
- Bounded API conversation histories, publication snapshot privacy checks with OCR, and dependency auditing.
- Collision-resistant API session identities with locked, atomic updates and migration of earlier histories.
- Protected trace files with best-effort credential redaction.
- Provider-specific tool restrictions and configurable terminal colors with pipe-safe defaults.
- Reproducible locked builds, native CI artifacts and checksums, MIT license and public documentation.

- Cross-platform Rust wrapper for Antigravity, Codex, Claude, Google and OpenAI-compatible chat APIs.
- Named API sessions, screenshot attachments, native screenshot capture, terminal context and personal gateway.
- Lean one-turn execution, backend model selection, optional telemetry and concise output modes.
