# Mewser v2

Mewser v2 is a text-first resilient browsing daemon and offline web UI designed to work over MasterDNS tunnels. On Android, it runs as a Foreground Service with Chrome Custom Tabs and does **not** occupy the OS VPN slot.

> **Legacy v0.1.3 GTK Desktop Browser:** Archived on branch `legacy/v0.1-gtk` and tag `v0.1.3-legacy-gtk`.

## Architecture

```text
User Browser / Android Custom Tab
  -> 127.0.0.1 Local Daemon (mewser-daemon + embedded offline web-ui/)
  -> MasterDNS Tunnel (SOCKS5 / Fixed-TCP)
  -> mewser-gateway (VPS: /extract, /search with zstd compression)
  -> Internet
```

See [ARCHITECTURE.md](ARCHITECTURE.md) for details and [AGENTS.md](AGENTS.md) for repository guardrails.

### Workspace Crates

| Crate | Type | Role |
|---|---|---|
| `mewser-proto` | lib | Shared wire types and streaming `zstd` JSON codec |
| `mewser-core` | lib | `reqwest` (`rustls-tls` + `socks`) gateway client, SSRF/redaction helpers, atomic config, `MasterDnsController` |
| `mewser-daemon` | lib | Loopback-only `axum` daemon, embedded `web-ui/`, one-time auth bootstrap, SSE events |
| `mewser-gateway` | bin (`mewser-gateway`) | VPS `/health`, `/extract` (`scraper`), and `/search` (SearXNG / DuckDuckGo HTML) service |
| `mewser-runner` | bin (`mewser`) | Thin cross-platform CLI runner starting `mewser-daemon` and opening the default browser |
| `mewser-android-ffi` | `rlib` + `cdylib` (`libmewser_android.so`) | JNI bridge hosted by the minimal Kotlin Foreground Service wrapper in `android/` |

### Localhost Security Model

- The daemon refuses to bind non-loopback addresses.
- Startup prints a one-time `/auth?t=<token>` URL exchanged for an `HttpOnly; SameSite=Strict` session cookie (`mewser_session`).
- All routes validate the `Host` header (`127.0.0.1:<port>` or `localhost:<port>`); `POST /api/*` routes also enforce `Origin` / `Sec-Fetch-Site` checks.
- Untrusted HTML/search content is escaped before rendering, and secrets are masked in `Debug` output, logs, and `GET /api/config`.

## Quickstart

### 1. Desktop Runner

Prebuilt portable desktop bundles (including `masterdns-client` side-by-side) for Linux (`x86_64`), Windows (`x86_64`), and macOS (`arm64` / `x86_64`) are built via GitHub Actions (downloadable from the **Actions** tab or attached to **Releases** on `v*` tags).

To run from source, install the `MasterDnsVPN` Go client binary once (auto-detected by `mewser`):

```bash
./scripts/fetch-masterdns.sh
```

```bash
cargo run --release -p mewser-runner
```

Options (also configurable via environment variables):

- `--bind <addr>` (`MEWSER_BIND`, default `127.0.0.1:4041`)
- `--config <path>` (`MEWSER_CONFIG`, defaults to OS config dir, e.g. `~/.config/mewser/config.json`)
- `--masterdns-bin <path>` (`MEWSER_MASTERDNS_BIN`)
- `--no-browser` (skip launching the default browser)

### 2. Deploy `mewser-gateway` on a VPS

Run the interactive installer (prompts for **native `systemd`** [default, no Docker] or **Docker Compose + SearXNG**, and **SOCKS5** [default, VPS IPv4 locked to `lo`] vs **Fixed-TCP**; also supports `--mode systemd|docker`, `--tunnel socks5|tcp`, `--dir`, and `--bind`):

```bash
curl -fsSL https://raw.githubusercontent.com/arshiacomplus/Mewser/main/scripts/install-gateway.sh | sudo bash
```

Or deploy manually with Docker Compose:

```bash
cd deploy/gateway
cp .env.example .env
# Generate a strong token and set MEWSER_GATEWAY_AUTH_TOKEN in .env:
#   openssl rand -hex 32
# Also replace server.secret_key in searxng/settings.yml before deploying.
docker compose up -d --build
```

`mewser-gateway` binds to `127.0.0.1:4040` on the VPS host (intended to sit behind your MasterDNS server). SearXNG runs on the internal Docker network with no public port exposed.

### 3. Build Android JNI & APK

Prebuilt `arm64-v8a` debug APKs are built automatically via GitHub Actions (downloadable from the **Actions** tab or attached to **Releases** on `v*` tags).

To build locally, you need `cargo-ndk`, the Android NDK, and the `arm64-v8a` Rust target (`rustup target add aarch64-linux-android`):

```bash
./scripts/build-android-jni.sh
```

Optionally place your `arm64-v8a` MasterDNS client binary at `android/app/src/main/jniLibs/arm64-v8a/libmasterdns.so` — `MewserService` detects it automatically. Then open `android/` in Android Studio or build with Gradle.

## Verification

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## License

Licensed under `GPL-3.0-only`. See [LICENSE](LICENSE).
