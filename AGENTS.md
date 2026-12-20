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
