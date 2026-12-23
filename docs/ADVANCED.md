# Advanced configuration and privacy

## Gateway configuration

The server's default API profile is its configured `netrc_machine`. Add named profiles using repeatable `--allow-api-profile NAME` flags or `"server_api_profiles": ["deepinfra"]` in the host configuration. The client chooses an approved name and the host resolves its endpoint and credential. A server-owned `--endpoint` override applies to its default API profile, or to Google when the server starts with `--google`. Arbitrary client endpoints and HTTP redirects are rejected. Google gateway requests use Google's default endpoint unless the server explicitly configures its Google endpoint.

Use the gateway on a private, trusted LAN for a single operator. Configure a bearer token for every networked deployment, including when the server listens on loopback behind SSH or HTTPS. A token is mandatory for non-loopback binding, including direct HTTP with `--allow-insecure-lan`. The recommended encrypted transport is SSH forwarding to the loopback listener. An HTTPS reverse proxy is optional. Direct HTTP exposes tokens and request/response content in cleartext to anyone who can observe that traffic. The server accepts up to 32 simultaneous connections and 16 requests. It allows 10 seconds for HTTP headers and 30 seconds for the request body, which is limited to 20 MB. Provider execution uses the host timeout and client-requested timeouts must fit within that limit. Responses are limited to 16 MB. Base64 increases attachment size, so the maximum remote image is slightly smaller than the standalone 15 MB limit.

An authenticated client acts as the same trusted operator and can access allowed providers and shared histories. The server forces file tools off. For Antigravity, Codex and Claude, remote web or resumed-agent requests require explicit `--allow-remote-agent-tools` or `"server_allow_agent_tools": true`. Antigravity uses its plan and sandbox flags, Codex uses its read-only sandbox, and Claude uses its selected tools. Claude remote images additionally use restricted mode and an attachment-specific read permission, which requires a recent Claude Code CLI with `--restricted` support. Their effective capabilities depend on the installed provider and its version. Use a dedicated host account or isolated environment if the host contains sensitive files.

The wrapper prints suggested commands. In opt-in tool modes, provider agents can invoke their own tools subject to their sandbox and permissions. Codex uses its read-only sandbox and enables shell tools only with explicit file mode. Claude receives a selected tool list and an empty MCP configuration. Direct chat APIs support text and attachments when the selected model accepts them. Web and local file tools require an appropriate agent backend.

Clients inherit the server's backend, model, API profile, response style, turns, web setting and timeout. Explicit CLI options and keys present in the client configuration override individual settings. An explicitly selected different backend uses its configured model from `models` or the backend's default. A client can use a minimal configuration file to inherit other host settings.

## Secure LAN transport

### SSH tunnel (recommended)

Start the host with a private bearer token as shown in the [README](../README.md#1-start-the-server) and a loopback listener on port 8765. With an SSH server that permits local port forwarding on the host, verify its SSH host key against a trusted source. On a client with OpenSSH, run:

```bash
ssh -N -o ExitOnForwardFailure=yes -L 127.0.0.1:18765:127.0.0.1:8765 user@server-host
```

Copy the bearer token to the client over a trusted channel, store it privately, and set the [client environment variables](../README.md#3-connect-clients-linux-macos-windows) in a second terminal. The local URL is `http://127.0.0.1:18765`. SSH encrypts traffic between the two machines.

### Optional HTTPS reverse proxy

If you already use an HTTPS reverse proxy, point it at `http://127.0.0.1:8765` on the same host and keep askai running with a bearer token. Restrict the HTTPS listener to your private LAN and use a hostname and certificate trusted by the client.

For example, a [Caddy](https://caddyserver.com/docs/caddyfile) configuration with an existing publicly trusted TLS certificate can use the following settings. Replace the example hostname, LAN IP and certificate paths with your own:

```caddyfile
{
    auto_https disable_redirects
}

https://askai.example.com:8443 {
    bind 192.0.2.10
    tls /path/to/fullchain.pem /path/to/privkey.pem
    reverse_proxy 127.0.0.1:8765
}
```

Resolve the hostname to the host's private LAN address on your LAN DNS, allow TCP 8443 only from trusted LAN devices, and keep port 8765 on loopback. The certificate must match the hostname and chain to a trusted root in the Rust client's bundled Mozilla certificate set. A public CA certificate can be obtained using [DNS-01 validation](https://letsencrypt.org/docs/challenge-types/#dns-01-challenge) while the gateway stays private.

For Caddy installed as a [Linux system service](https://caddyserver.com/docs/running), save the configuration in `/etc/caddy/Caddyfile`, ensure the Caddy service account can read the certificate and private key, then validate and reload:

```bash
sudo caddy validate --config /etc/caddy/Caddyfile --adapter caddyfile
sudo systemctl reload caddy
```

On the client, keep the bearer token configured and use:

```bash
export ASKAI_SERVER="https://askai.example.com:8443"
askai "Reply with OK."
```

On Windows PowerShell, set `$env:ASKAI_SERVER = "https://askai.example.com:8443"`. Keep certificate verification enabled. Use SSH forwarding if you do not have a certificate trusted by the stock client.

## Session storage

API session histories live in the state root followed by `sessions-v2/<backend>/<hex-profile>/<hex-session>.json`. The root is:

- `$XDG_STATE_HOME/askai` when set.
- `~/.local/state/askai` on Linux and macOS.
- `%LOCALAPPDATA%\askai` on Windows when set.

A DeepInfra session named `s1` uses `sessions-v2/api/64656570696e667261/7331.json`. This layout keeps distinct profile and session identities separate, including punctuation. Names support 1–100 UTF-8 bytes. Per-session file locks serialize concurrent calls across processes and history is saved through an atomic file replacement. API histories retain recent complete turns up to 200 messages or 64 MB, dropping the oldest complete turns when necessary. Existing oversized histories report an error so they can be backed up before choosing a new session.

The first request to an older named session imports its previous JSON file when present. Old releases could map different names to the same filename. Review any already-ambiguous old histories before migrating them. An invalid old or current history reports an error for recovery.

To reset a session, remove the corresponding JSON file while no requests are running. The provider CLI backends use their native conversation IDs or resume behavior. Consult the provider for session listing, retention and deletion.

## Logs and data handling

`--raw-log PATH` appends diagnostic JSONL. Request and response content, provider stdout and stderr, and images may be included. The implementation omits connection authorization headers, replaces known credential values, redacts common structured credential fields and omits endpoint query strings in API traces. Provider responses can still contain private or unfamiliar credential formats. Use the Unix file permissions applied by askai or a private directory on platforms with inherited access controls. On Unix, API credentials in `~/.netrc` require owner-only permissions (for example, `chmod 600 ~/.netrc`).

Piped text, prompts and images go to the selected provider. A named API conversation persists its request and answer history locally, including attached content. For gateway calls, the host holds the credentials and session history. The gateway uses the host's raw log configuration.

## Legacy Python entry point

The current implementation is built with Cargo. The original root Python `askai`, shell wrapper and `test_askai.py` remain for compatibility. The legacy entry point accepts shared Rust configuration, ignores Rust-only settings, requires authentication and explicit opt-in for direct LAN HTTP, blocks credential-bearing redirects, and protects diagnostic traces. Its older provider/session capabilities may differ from the Rust implementation. Prefer the Rust executable for networked use. The compatibility server also bounds simultaneous connections and rejects explicitly empty tokens.
