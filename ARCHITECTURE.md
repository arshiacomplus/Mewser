# ARCHITECTURE.md

Mewser v2 is a text-first Resilient browsing stack. The legacy GTK/WebKit StandardWeb browser engine and local `PolicyProxy` are removed.

## Data Flow

```text
User Browser / Android Custom Tab
  -> 127.0.0.1 Local Daemon (mewser-daemon + embedded offline web-ui/)
  -> MasterDNS Tunnel (SOCKS5 / Fixed-TCP)
  -> mewser-gateway (VPS: /extract, /search with zstd compression)
  -> Internet
```

## Workspace Crates

- `mewser-proto` (lib): Shared protocol types and wire contracts.
- `mewser-core` (lib): Single MasterDNS tunnel implementation (SOCKS5 / Fixed-TCP) and core transport logic.
- `mewser-daemon` (lib): Localhost HTTP server serving the embedded offline `web-ui/` and API backed by `mewser-core`.
- `mewser-gateway` (bin `mewser-gateway`): VPS-side `/extract` and `/search` service using `zstd` compression.
- `mewser-runner` (bin `mewser`): Desktop/CLI runner hosting `mewser-daemon` and `mewser-core`.
- `mewser-android-ffi` (lib `rlib` + `cdylib`): JNI bridge for Android hosting `mewser-daemon`.

## Android Integration

Mewser v2 does **not** claim the OS VPN slot on Android. It runs inside an Android Foreground Service loading the JNI library (`libmewser_android.so`) and opens the local UI in Chrome Custom Tabs.

## Localhost Security Model

- Bootstrap uses a one-time authentication token to establish a session.
- Sessions are stored in an `HttpOnly; SameSite=Strict` cookie.
- Requests to the `127.0.0.1` daemon enforce strict `Host` and `Origin` validation.
