# Mewser v2

Mewser v2 is a text-first resilient browsing daemon and offline web UI designed to run over [MasterDnsVPN](https://github.com/masterking32/MasterDnsVPN) DNS tunnels. On Android, it runs as a Foreground Service with Chrome Custom Tabs and does **not** occupy the OS VPN slot.

> **Legacy v0.1.3 GTK Desktop Browser:** Archived on branch `legacy/v0.1-gtk` and tag `v0.1.3-legacy-gtk`.

## Architecture

```text
User Browser / Android Custom Tab
  -> 127.0.0.1 Local Daemon (mewser-daemon + embedded offline web-ui/)
  -> MasterDNS Tunnel (SOCKS5 / Fixed-TCP)
  -> mewser-gateway (VPS: /extract, /search with zstd compression)
  -> Internet
```

See [ARCHITECTURE.md](ARCHITECTURE.md) for details and [AGENTS.md](AGENTS.md) for engineering guardrails.

| Crate | Type | Role |
|---|---|---|
| `mewser-proto` | lib | Shared wire types and streaming `zstd` JSON codec |
| `mewser-core` | lib | `reqwest` (`rustls-tls` + `socks`) gateway client, SSRF/redaction helpers, atomic config, `MasterDnsController` |
| `mewser-daemon` | lib | Loopback-only `axum` daemon, embedded `web-ui/`, one-time auth bootstrap, SSE events |
| `mewser-gateway` | bin (`mewser-gateway`) | VPS `/health`, `/extract` (`scraper`), and `/search` (SearXNG / DuckDuckGo HTML) service |
| `mewser-runner` | bin (`mewser`) | Cross-platform CLI runner starting `mewser-daemon` and opening the default browser |
| `mewser-android-ffi` | `rlib` + `cdylib` (`libmewser_android.so`) | JNI bridge hosted by the Kotlin Foreground Service wrapper in `android/` |

### Localhost Security Model

- The daemon refuses to bind non-loopback addresses.
- Startup prints a one-time `/auth?t=<token>` URL exchanged for an `HttpOnly; SameSite=Lax` session cookie (`mewser_session`).
- All routes validate the `Host` header (`127.0.0.1:<port>` or `localhost:<port>`); `POST /api/*` routes also enforce `Origin` / `Sec-Fetch-Site` checks.
- Untrusted HTML and search results are escaped before rendering, and secrets are redacted in `Debug` output and logs.

---

## Client Quick Start

Download the latest `v0.2.0` package from **[GitHub Releases](https://github.com/arshiacomplus/Mewser/releases)**:

- **Android (`arm64-v8a`):** Install `mewser-android-arm64-debug.apk` (bundles `libmewser_android.so` and `libmasterdns.so`). Open the app, grant notification permission, and tap **Start / Open Mewser**.
- **Linux (`x86_64`):** Extract `mewser-linux-x86_64.tar.gz` and run `./mewser` (`masterdns-client` is bundled beside it).
- **Windows (`x86_64`):** Extract `mewser-windows-x86_64.zip` and run `mewser.exe` (`masterdns-client.exe` is bundled beside it).
- **macOS (`arm64` / `x86_64`):** Extract the matching `.tar.gz` and run `./mewser` (run `xattr -d com.apple.quarantine mewser masterdns-client` if Gatekeeper blocks unsigned binaries).

Open **Settings** (`/settings`), paste the values printed by the server installer below, click **Save Settings**, then **Connect**.

---

## Server Deployment (Full Stack — One Command)

Installs both **`mewser-gateway`** and **`MasterDnsVPN` server** as `systemd` services on a Linux VPS.

### Step 1: Configure DNS Records

Create two records in your DNS provider (if using Cloudflare, set the `A` record to **DNS Only**, grey cloud):

| Type | Name | Value |
|---|---|---|
| `A` | `ns1.example.com` | `<VPS_PUBLIC_IP>` |
| `NS` | `t.example.com` | `ns1.example.com` |

### Step 2: Run the Installer

**Fixed-TCP mode (Recommended for dedicated/public Mewser servers):**
Locks the MasterDNS server strictly to forwarding into `127.0.0.1:4040`, leaving zero open SOCKS5 proxy surface even if tunnel keys leak.

```bash
curl -fsSL https://raw.githubusercontent.com/arshiacomplus/Mewser/main/scripts/install-gateway.sh \
  | sudo bash -s -- --with-masterdns --domain t.example.com --tunnel tcp
```

**SOCKS5 mode (Personal multi-purpose server):**
Useful if you also want to reuse the same MasterDnsVPN server as a general SOCKS5 tunnel. Binds `mewser-gateway` to the VPS primary IPv4 and locks port `4040` to loopback (`lo`) via persistent `iptables` rules.

```bash
curl -fsSL https://raw.githubusercontent.com/arshiacomplus/Mewser/main/scripts/install-gateway.sh \
  | sudo bash -s -- --with-masterdns --domain t.example.com --tunnel socks5
```

Pass `--encryption-method <0..5>` (default `1` = XOR) or `--mode docker` (adds SearXNG multi-engine search) as needed. At the end, the installer prints a copy-pasteable **Mewser Client Settings** block (`Tunnel Domain`, `Encryption Method`, `Encryption Key`, `Transport Mode`, `Gateway Endpoint`, and `Gateway Auth Token`).

### Step 3: Firewall

Allow DNS tunnel traffic on UDP port `53` and keep TCP port `4040` closed to the internet:

```bash
sudo ufw allow 53/udp
```

---

## Server Deployment (Gateway-Only)

If you already run a `MasterDnsVPN` server, omit `--with-masterdns`:

```bash
# Native systemd (lightweight, DuckDuckGo search, no Docker)
curl -fsSL https://raw.githubusercontent.com/arshiacomplus/Mewser/main/scripts/install-gateway.sh \
  | sudo bash -s -- --mode systemd --tunnel socks5

# Docker Compose (mewser-gateway + private SearXNG)
curl -fsSL https://raw.githubusercontent.com/arshiacomplus/Mewser/main/scripts/install-gateway.sh \
  | sudo bash -s -- --mode docker --tunnel socks5
```

Or run Docker Compose manually from `deploy/gateway/`:

```bash
cd deploy/gateway
cp .env.example .env
# Set MEWSER_GATEWAY_AUTH_TOKEN=$(openssl rand -hex 32) in .env
# Replace server.secret_key in searxng/settings.yml before deploying
docker compose up -d --build
```

---

## Troubleshooting

- **UDP port 53 already in use (`systemd-resolved`):**
  ```bash
  sudo mkdir -p /etc/systemd/resolved.conf.d
  printf '[Resolve]\nDNSStubListener=no\n' | sudo tee /etc/systemd/resolved.conf.d/disable-stub.conf
  sudo systemctl restart systemd-resolved
  sudo systemctl restart masterdns-server.service
  ```
- **Check service status & logs:**
  ```bash
  sudo systemctl status mewser-gateway masterdns-server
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
