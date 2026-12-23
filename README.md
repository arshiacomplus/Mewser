# Mewser

Mewser is a text-first resilient browsing daemon and offline web UI built for constrained and filtered networks. On Android, it runs as a Foreground Service with Chrome Custom Tabs and does **not** occupy the OS VPN slot.

> **Legacy v0.1.3 GTK Desktop Browser:** Archived on branch `legacy/v0.1-gtk` and tag `v0.1.3-legacy-gtk`.

## Highlights (v0.3.0)

- **Three Connection Modes:** Bundled **[MasterDnsVPN](https://github.com/masterking32/MasterDnsVPN)** DNS tunnel (`SOCKS5` / `Fixed-TCP`), **Custom Proxy** (`socks5h://`, `socks5://`, `http://`, `https://` with optional auth), and **Direct HTTPS**.
- **Multi-Profile & Auto-Failover:** Named server profiles, quick header switcher across all pages, optional fallback failover across `Direct`/`Custom Proxy` profiles, and one-click **`mewser://v1/...`** import/export links.
- **Live DNS Resolver Scanner:** Native RFC 1035 + EDNS0 UDP scanner inside Settings with IPv4 CIDR expansion, RTT & packet-loss measurement, `.invalid.` hijack detection, tunnel-domain probing, and one-click healthy resolver apply.
- **Smart Bilingual Reader:** `dir="auto"` for Persian/Arabic RTL and English LTR, collapsible Table of Contents, reading-time estimate, font-size and width controls, and keyboard shortcuts (`/`, `Esc`, `b`, `-`, `=`).
- **Bandwidth Visibility & Offline Library:** Live `zstd` savings stats bar, offline saved articles (`/bookmarks/{id}` works even disconnected), quick `site:` filter chips, recent searches, and installable PWA manifest.
- **On-Demand Image Proxy:** Zero-auto-load reader image cards under strict CSP (`img-src 'self' blob: data:`); clicking **Load Image** (or **Load All Images**) fetches pure-Rust downscaled baseline JPEG over the tunnel.

## Architecture

```text
User Browser / Android Custom Tab (PWA-ready offline web-ui/)
  -> 127.0.0.1 Local Daemon (mewser-daemon)
  -> MasterDNS Tunnel | Custom Proxy | Direct HTTPS
  -> mewser-gateway (VPS: /extract, /search, /image with zstd + JPEG compression)
  -> Internet
```

See [ARCHITECTURE.md](ARCHITECTURE.md) for details and [AGENTS.md](AGENTS.md) for engineering guardrails.

| Crate | Type | Role |
|---|---|---|
| `mewser-proto` | lib | Shared wire types, `ImageRequest`, and streaming `zstd` JSON codec |
| `mewser-core` | lib | Multi-backend gateway client, `FetchMetrics`, `mewser://` codec, bookmarks, UDP DNS scanner, `MasterDnsController` |
| `mewser-daemon` | lib | Loopback-only `axum` daemon, embedded `web-ui/`, auth/CSRF, SSE events, offline bookmarks & image proxy |
| `mewser-gateway` | bin (`mewser-gateway`) | VPS `/health`, `/extract`, `/search` (SearXNG / DuckDuckGo), and pure-Rust `/image` transcoder |
| `mewser-runner` | bin (`mewser`) | Cross-platform CLI runner starting `mewser-daemon` and opening the default browser |
| `mewser-android-ffi` | `rlib` + `cdylib` (`libmewser_android.so`) | JNI bridge hosted by the Kotlin Foreground Service wrapper in `android/` |

### Localhost Security Model

- Refuses to bind non-loopback addresses.
- Startup prints a one-time `/auth?t=<token>` URL exchanged for an `HttpOnly; SameSite=Lax` cookie (`mewser_session`).
- Enforces `Host` validation (`127.0.0.1:<port>` / `localhost:<port>`) on all routes and `Origin` / `Sec-Fetch-Site` CSRF checks on mutating `/api/*` routes.
- Escapes all untrusted HTML/text, enforces strict reader CSP blocking direct external image loads, and redacts secrets in `Debug` output and logs.

---

## Client Quick Start

Download the latest release from **[GitHub Releases](https://github.com/arshiacomplus/Mewser/releases)**:

- **Android (`arm64-v8a`):** Install `mewser-android-arm64-debug.apk` (bundles `libmewser_android.so` and `libmasterdns.so`). Open the app, grant notification permission, and tap **Start / Open Mewser**.
- **Linux (`x86_64`):** Extract `mewser-linux-x86_64.tar.gz` and run `./mewser` (`masterdns-client` is bundled beside it).
- **Windows (`x86_64`):** Extract `mewser-windows-x86_64.zip` and run `mewser.exe` (`masterdns-client.exe` is bundled beside it).
- **macOS (`arm64` / `x86_64`):** Extract the matching `.tar.gz` and run `./mewser` (run `xattr -d com.apple.quarantine mewser masterdns-client` if Gatekeeper blocks unsigned binaries).

Open **Settings** (`/settings`), paste the **`mewser://v1/...`** import link printed by the server installer, click **Import**, then **Connect**.

---

## Server Deployment

By default, `--mode systemd` downloads the prebuilt `mewser-gateway` release binary (`amd64` / `arm64`, SHA-256 verified) in seconds — no `git`, `rustup`, or `gcc` required. Pass `--from-source` to compile locally instead.

### 1. Full Stack: MasterDNS + Gateway (One Command)

First create DNS records (Cloudflare `A` record set to **DNS Only**, grey cloud):

| Type | Name | Value |
|---|---|---|
| `A` | `ns1.example.com` | `<VPS_PUBLIC_IP>` |
| `NS` | `t.example.com` | `ns1.example.com` |

```bash
# Fixed-TCP mode (recommended: locks MasterDNS strictly to 127.0.0.1:4040)
curl -fsSL https://raw.githubusercontent.com/arshiacomplus/Mewser/main/scripts/install-gateway.sh \
  | sudo bash -s -- --with-masterdns --domain t.example.com --tunnel tcp

# SOCKS5 mode (locks port 4040 to loopback `lo` via persistent iptables rules)
curl -fsSL https://raw.githubusercontent.com/arshiacomplus/Mewser/main/scripts/install-gateway.sh \
  | sudo bash -s -- --with-masterdns --domain t.example.com --tunnel socks5
```

Allow UDP port `53` and keep TCP port `4040` closed:

```bash
sudo ufw allow 53/udp
```

### 2. Standalone HTTPS Gateway (Direct HTTPS / Custom Proxy)

Installs `mewser-gateway` on `127.0.0.1:4040` behind **Caddy** with automatic TLS certificates and prints a ready-to-paste `mewser://v1/...` Direct HTTPS link:

```bash
curl -fsSL https://raw.githubusercontent.com/arshiacomplus/Mewser/main/scripts/install-gateway.sh \
  | sudo bash -s -- --tls-domain gw.example.com
```

Allow HTTP/HTTPS for Caddy and keep TCP port `4040` closed:

```bash
sudo ufw allow 80,443/tcp
```

### 3. Gateway-Only (Existing MasterDNS Server or Docker + SearXNG)

```bash
# Native systemd (prebuilt binary, DuckDuckGo search, ~15MB RAM)
curl -fsSL https://raw.githubusercontent.com/arshiacomplus/Mewser/main/scripts/install-gateway.sh \
  | sudo bash -s -- --mode systemd --tunnel socks5

# Build from source instead of prebuilt binary
curl -fsSL https://raw.githubusercontent.com/arshiacomplus/Mewser/main/scripts/install-gateway.sh \
  | sudo bash -s -- --mode systemd --tunnel tcp --from-source

# Docker Compose (mewser-gateway + private SearXNG multi-engine search)
curl -fsSL https://raw.githubusercontent.com/arshiacomplus/Mewser/main/scripts/install-gateway.sh \
  | sudo bash -s -- --mode docker --tunnel socks5
```

At the end of every install mode, the script prints a copy-pasteable **`mewser://v1/...`** Import Link for one-click client setup.

---

## Troubleshooting

- **UDP port 53 occupied (`systemd-resolved`):**
  ```bash
  sudo mkdir -p /etc/systemd/resolved.conf.d
  printf '[Resolve]\nDNSStubListener=no\n' | sudo tee /etc/systemd/resolved.conf.d/disable-stub.conf
  sudo systemctl restart systemd-resolved
  sudo systemctl restart masterdns-server.service
  ```
- **Check service status & logs:**
  ```bash
  sudo systemctl status mewser-gateway masterdns-server caddy
  sudo journalctl -u mewser-gateway -u masterdns-server -f
  ```
- **Verify DNS delegation:**
  ```bash
  dig NS t.example.com +short   # Should return: ns1.example.com.
  dig A ns1.example.com +short  # Should return: <VPS_PUBLIC_IP>
  ```

---

## Building from Source

```bash
# Desktop runner (fetch MasterDnsVPN client binary once)
./scripts/fetch-masterdns.sh
cargo run --release -p mewser-runner

# Android JNI library (requires cargo-ndk + Android NDK + aarch64-linux-android target)
./scripts/fetch-masterdns.sh --android
./scripts/build-android-jni.sh

# Verification suite
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## License

Licensed under `GPL-3.0-only`. See [LICENSE](LICENSE).
