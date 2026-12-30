# AGENTS.md

Mandatory engineering guardrails for Mewser v2.

## 1. No God-Files

- Keep every source file focused on a single responsibility.
- Target under 250–300 lines per file. Split modules early rather than growing monoliths.

## 2. Strict Dependency DAG (One-Way Only)

```text
mewser-proto
  ├── mewser-core
  │     └── mewser-daemon
  │           ├── mewser-runner
  │           └── mewser-android-ffi
  └── mewser-gateway
```

- `mewser-proto` -> `mewser-core` -> `mewser-daemon` -> (`mewser-runner` | `mewser-android-ffi`)
- `mewser-proto` -> `mewser-gateway`
- Never introduce cyclic or inverted dependencies.

## 3. No Hand-Rolled Protocols

- Do not write raw HTTP/1.1 string parsers or duplicate SOCKS5 handshakes.
- Use `tokio`, `axum`, and a single tunnel implementation inside `mewser-core`.

## 4. Event-Driven Only

- No 500ms polling loops or nested `Arc<Mutex<...>>` state traps.
- Coordinate state and work with `tokio::sync::watch` and `tokio::sync::mpsc` channels.

## 5. Clean Production Code

- Never put screenshot hooks, `MEWSER_MOCK_*` environment hacks, or test fixtures inside production `src/` code.
- Keep tests in `tests/` or `#[cfg(test)]` modules.

## 6. Scope & Quality Gate

- Only touch files relevant to the active phase.
- Every task must pass:
  - `cargo fmt --check`
  - `cargo clippy --workspace --all-targets -- -D warnings`
  - `cargo test --workspace`

## 7. Wire & Serde Contract Alignment

- Always verify JSON field names, enum tags (`"master_dns"`, `"custom_proxy"`, `"direct"`, `"fixed_tcp"`, `"socks5"`), and API routes used in `web-ui/` against `crates/mewser-core/src/config.rs`, `crates/mewser-proto/`, and `crates/mewser-daemon/`.
- Keep `ConnectionBackend::MasterDns` canonical tag as `"master_dns"` across Rust, JS, HTML, and shell scripts.

## 8. Offline UI & Warm Minimal Gray Discipline

- `web-ui/` is embedded via `rust-embed`: zero external CDNs, fonts, scripts, or external `<img src="https://...">` tags in Reader mode.
- Dark surfaces: `#161819` (bg), `#1E2022` (surface), `#25282B` (elevated), `#2F3338` (border), `#E8EAED` (text), `#9AA0A6` (muted), `#8AB4F8` (accent).
- Mobile-first: `390x844` viewport must have zero horizontal overflow, clean single-row headers, crisp inline SVG icons, and no awkward wrapping. Respect `prefers-color-scheme: dark` when no explicit theme is saved.

## 9. Secrets, Browser Verification & Commit Policy

- Never stage, commit, or log `.jks`, `.b64`, `.pem`, auth tokens, or encryption keys.
- For any `web-ui/` or `renderer.rs` change, start `mewser-runner` against a temp config, verify the rendered pages in a real browser at `390x844` and `1280x800` with zero console/network errors, save PNG screenshots to `/tmp/mewser-review/`, and stop `mewser-runner`.
- Run `@mewser-verifier` before stopping and fix any `FAIL` findings until `VERDICT: PASS`.
- Never run `git commit` or `git tag` unless explicitly instructed by the user.
