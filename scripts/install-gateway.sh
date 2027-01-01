#!/usr/bin/env bash
set -euo pipefail

REPO_URL="https://github.com/arshiacomplus/Mewser.git"
RELEASE_BASE_URL="https://github.com/arshiacomplus/Mewser/releases/latest/download"
MEWSER_DIR="/opt/mewser"
BIND_ADDR="127.0.0.1:4040"
BIND_EXPLICIT=0
MODE=""
TUNNEL=""
FROM_SOURCE=0
TLS_DOMAIN=""
WITH_MASTERDNS=0
MASTERDNS_DOMAIN=""
ENCRYPTION_METHOD="1"
MASTERDNS_DIR="/opt/masterdns"
FIREWALL_HELPER="/usr/local/sbin/mewser-gateway-firewall.sh"
CLEANUP_DIRS=()

cleanup_tmp() {
    local dir
    for dir in "${CLEANUP_DIRS[@]:-}"; do
        if [[ -n "${dir}" && -d "${dir}" ]]; then
            rm -rf "${dir}"
        fi
    done
}
trap cleanup_tmp EXIT

make_tmp_dir() {
    local d
    d="$(mktemp -d)"
    CLEANUP_DIRS+=("${d}")
    printf '%s' "${d}"
}

usage() {
    cat <<'EOF'
Usage: install-gateway.sh [OPTIONS]

Options:
  --mode <systemd|docker>     Installation mode (default: interactive prompt, defaults to systemd)
  --tunnel <socks5|tcp>       MasterDNS tunnel mode (default: interactive prompt, defaults to socks5)
  --dir <path>                Repository directory for docker/--from-source (default: /opt/mewser)
  --bind <addr>               Override gateway bind address (e.g. 203.0.113.10:4040 or 127.0.0.1:4040)
  --from-source               Build mewser-gateway from source instead of downloading prebuilt binary
  --tls-domain <DOMAIN>       Enable standalone HTTPS via Caddy reverse proxy (binds gateway to 127.0.0.1)
  --with-masterdns            Also install & configure MasterDnsVPN server as a systemd service
  --domain <DOMAIN>           Delegated NS tunnel subdomain (required with --with-masterdns)
  --encryption-method <0..5>  MasterDNS DATA_ENCRYPTION_METHOD (default: 1 = XOR)
  -h, --help                  Show this help message
EOF
}

die() {
    echo "ERROR: $*" >&2
    exit 1
}

require_cmd() {
    command -v "$1" >/dev/null 2>&1 || die "Required command '$1' not found. Please install it first."
}

validate_domain() {
    local domain="$1"
    local flag="$2"
    if [[ ! "${domain}" =~ ^[A-Za-z0-9]([A-Za-z0-9.-]*[A-Za-z0-9])?$ ]] \
        || [[ "${domain}" != *.* ]] \
        || [[ "${domain}" == *..* ]]; then
        die "Invalid ${flag} '${domain}'. Provide a valid domain name (e.g. gw.example.com)."
    fi
}

is_loopback_bind() {
    local addr="$1"
    [[ "${addr}" == 127.0.0.1:* || "${addr}" == localhost:* || "${addr}" == \[::1\]:* ]]
}

read_env_token() {
    local file="$1"
    [[ -f "$file" ]] || return 1
    local raw
    raw="$(grep -E '^MEWSER_GATEWAY_AUTH_TOKEN=' "$file" | head -n1 | cut -d'=' -f2- || true)"
    raw="${raw%\"}"
    raw="${raw#\"}"
    raw="${raw%\'}"
    raw="${raw#\'}"
    [[ -n "$raw" ]] || return 1
    printf '%s' "$raw"
}

detect_primary_ipv4() {
    local ip=""
    if command -v ip >/dev/null 2>&1; then
        ip="$(ip -4 route get 1.1.1.1 2>/dev/null | awk '{for(i=1;i<=NF;i++) if($i=="src") {print $(i+1); exit}}' || true)"
    fi
    if [[ -z "${ip}" ]] && command -v hostname >/dev/null 2>&1; then
        ip="$(hostname -I 2>/dev/null | awk '{print $1}' || true)"
    fi
    printf '%s' "${ip}"
}

sync_repo() {
    require_cmd git
    echo "==> Syncing repository into ${MEWSER_DIR}..."
    if [[ -d "${MEWSER_DIR}/.git" ]]; then
        git -C "${MEWSER_DIR}" fetch origin
        git -C "${MEWSER_DIR}" checkout main
        git -C "${MEWSER_DIR}" pull --ff-only
    elif [[ -e "${MEWSER_DIR}" ]]; then
        die "${MEWSER_DIR} already exists and is not a Git repository."
    else
        mkdir -p "$(dirname "${MEWSER_DIR}")"
        git clone "${REPO_URL}" "${MEWSER_DIR}"
    fi
}

install_prebuilt_gateway() {
    local host_arch gw_arch tmp archive checksums expected_line
    host_arch="$(uname -m)"
    case "${host_arch}" in
        x86_64|amd64) gw_arch="amd64" ;;
        aarch64|arm64) gw_arch="arm64" ;;
        *)
            echo "==> No prebuilt mewser-gateway binary for architecture '${host_arch}'."
            return 1
            ;;
    esac

    local asset="mewser-gateway-linux-${gw_arch}.tar.gz"
    local url="${RELEASE_BASE_URL}/${asset}"
    local checksums_url="${RELEASE_BASE_URL}/mewser-gateway-checksums.txt"
    tmp="$(make_tmp_dir)"
    archive="${tmp}/${asset}"
    checksums="${tmp}/mewser-gateway-checksums.txt"

    echo "==> Downloading prebuilt binary ${url}..."
    if ! curl -fsSL -o "${archive}" "${url}"; then
        echo "==> Prebuilt binary unavailable at ${url}; falling back to source build."
        return 1
    fi

    if curl -fsSL -o "${checksums}" "${checksums_url}" 2>/dev/null; then
        expected_line="$(grep -E "  ${asset}\$" "${checksums}" || true)"
        if [[ -n "${expected_line}" ]] && command -v sha256sum >/dev/null 2>&1; then
            echo "==> Verifying SHA-256 checksum..."
            (
                cd "${tmp}"
                printf '%s\n' "${expected_line}" | sha256sum -c -
            ) || die "SHA-256 checksum verification failed for ${asset}."
        fi
    fi

    tar -xzf "${archive}" -C "${tmp}"
    [[ -f "${tmp}/mewser-gateway" ]] || {
        echo "==> Prebuilt archive did not contain mewser-gateway; falling back to source build."
        return 1
    }
    install -m 0755 "${tmp}/mewser-gateway" /usr/local/bin/mewser-gateway
    echo "==> Installed prebuilt /usr/local/bin/mewser-gateway (${gw_arch})."
    return 0
}

build_gateway_from_source() {
    sync_repo

    if [[ -d "/root/.cargo/bin" ]]; then
        export PATH="/root/.cargo/bin:${PATH}"
    fi
    if [[ -d "${HOME}/.cargo/bin" ]]; then
        export PATH="${HOME}/.cargo/bin:${PATH}"
    fi
    if ! command -v cargo >/dev/null 2>&1; then
        echo "==> Installing minimal Rust toolchain via rustup..."
        curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
        # shellcheck disable=SC1091
        source "${HOME}/.cargo/env"
    fi

    if ! command -v cc >/dev/null 2>&1 && ! command -v gcc >/dev/null 2>&1; then
        echo "==> Installing C compiler and pkg-config..."
        if command -v apt-get >/dev/null 2>&1; then
            DEBIAN_FRONTEND=noninteractive apt-get update
            DEBIAN_FRONTEND=noninteractive apt-get install -y build-essential pkg-config
        elif command -v dnf >/dev/null 2>&1; then
            dnf install -y gcc pkgconf-pkg-config
        elif command -v yum >/dev/null 2>&1; then
            yum install -y gcc pkgconfig
        elif command -v apk >/dev/null 2>&1; then
            apk add --no-cache build-base pkgconfig
        elif command -v pacman >/dev/null 2>&1; then
            pacman -Sy --noconfirm base-devel pkgconf
        fi
    fi

    if ! command -v cc >/dev/null 2>&1 && ! command -v gcc >/dev/null 2>&1; then
        die "C compiler (cc/gcc) not found. Install build-essential (Debian/Ubuntu) or equivalent and re-run."
    fi

    echo "==> Building release binary from source (this may take a few minutes on small VPS instances)..."
    (
        cd "${MEWSER_DIR}"
        cargo build --release --locked -p mewser-gateway
    )
    install -m 0755 "${MEWSER_DIR}/target/release/mewser-gateway" /usr/local/bin/mewser-gateway
}

install_caddy_and_configure_tls() {
    local domain="$1"
    local port="$2"

    echo "==> Configuring standalone HTTPS via Caddy for ${domain} -> 127.0.0.1:${port}..."
    if ! command -v caddy >/dev/null 2>&1; then
        if command -v apt-get >/dev/null 2>&1; then
            DEBIAN_FRONTEND=noninteractive apt-get update || true
            DEBIAN_FRONTEND=noninteractive apt-get install -y caddy || true
        elif command -v dnf >/dev/null 2>&1; then
            dnf install -y caddy || true
        elif command -v yum >/dev/null 2>&1; then
            yum install -y caddy || true
        elif command -v apk >/dev/null 2>&1; then
            apk add --no-cache caddy || true
        elif command -v pacman >/dev/null 2>&1; then
            pacman -Sy --noconfirm caddy || true
        fi
    fi

    if ! command -v caddy >/dev/null 2>&1; then
        local host_arch caddy_arch tmp
        host_arch="$(uname -m)"
        case "${host_arch}" in
            x86_64|amd64) caddy_arch="amd64" ;;
            aarch64|arm64) caddy_arch="arm64" ;;
            *) die "Caddy package unavailable and unsupported architecture '${host_arch}' for static download." ;;
        esac
        tmp="$(make_tmp_dir)"
        echo "==> Downloading Caddy binary for linux/${caddy_arch}..."
        curl -fsSL "https://caddyserver.com/api/download?os=linux&arch=${caddy_arch}" -o "${tmp}/caddy"
        install -m 0755 "${tmp}/caddy" /usr/local/bin/caddy

        if ! id -u caddy >/dev/null 2>&1; then
            useradd --system --home-dir /var/lib/caddy --create-home --shell /usr/sbin/nologin caddy
        fi
        cat > /etc/systemd/system/caddy.service <<'EOF'
[Unit]
Description=Caddy
After=network.target network-online.target
Requires=network-online.target

[Service]
Type=notify
User=caddy
Group=caddy
ExecStart=/usr/local/bin/caddy run --environ --config /etc/caddy/Caddyfile
ExecReload=/usr/local/bin/caddy reload --config /etc/caddy/Caddyfile --force
TimeoutStopSec=5s
AmbientCapabilities=CAP_NET_BIND_SERVICE
Restart=on-failure

[Install]
WantedBy=multi-user.target
EOF
    fi

    mkdir -p /etc/caddy/conf.d
    cat > /etc/caddy/conf.d/mewser.caddy <<EOF
${domain} {
    reverse_proxy 127.0.0.1:${port}
}
EOF

    if [[ ! -f /etc/caddy/Caddyfile ]]; then
        printf 'import /etc/caddy/conf.d/*.caddy\n' > /etc/caddy/Caddyfile
    elif ! grep -q '/etc/caddy/conf.d/\*\.caddy' /etc/caddy/Caddyfile; then
        printf '\nimport /etc/caddy/conf.d/*.caddy\n' >> /etc/caddy/Caddyfile
    fi

    require_cmd systemctl
    systemctl daemon-reload
    systemctl enable --now caddy.service
    systemctl reload caddy.service || systemctl restart caddy.service
}

write_firewall_helper() {
    local chain="$1"
    local port="$2"
    cat > "${FIREWALL_HELPER}" <<EOF
#!/usr/bin/env bash
set -euo pipefail
if ! command -v iptables >/dev/null 2>&1; then
    echo "WARNING: iptables not found; skipping firewall lock for port ${port}." >&2
    exit 0
fi
if ! iptables -L "${chain}" >/dev/null 2>&1; then
    exit 0
fi
iptables -C "${chain}" -i lo -p tcp --dport "${port}" -j ACCEPT 2>/dev/null \
    || iptables -I "${chain}" 1 -i lo -p tcp --dport "${port}" -j ACCEPT
iptables -C "${chain}" ! -i lo -p tcp --dport "${port}" -j DROP 2>/dev/null \
    || iptables -I "${chain}" 2 ! -i lo -p tcp --dport "${port}" -j DROP
EOF
    chmod 0755 "${FIREWALL_HELPER}"
}

set_toml_kv() {
    local file="$1"
    local key="$2"
    local value="$3"
    local tmp
    tmp="$(mktemp)"
    awk -v k="${key}" -v v="${value}" '
        BEGIN { updated = 0 }
        $0 ~ ("^[[:space:]]*" k "[[:space:]]*=") {
            if (!updated) {
                print k " = " v
                updated = 1
            }
            next
        }
        { print }
        END {
            if (!updated) {
                print k " = " v
            }
        }
    ' "${file}" > "${tmp}"
    mv "${tmp}" "${file}"
}

extract_zip_archive() {
    local archive="$1"
    local dest="$2"
    if ! command -v unzip >/dev/null 2>&1; then
        if command -v apt-get >/dev/null 2>&1; then
            DEBIAN_FRONTEND=noninteractive apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y unzip || true
        elif command -v dnf >/dev/null 2>&1; then
            dnf install -y unzip || true
        elif command -v yum >/dev/null 2>&1; then
            yum install -y unzip || true
        elif command -v apk >/dev/null 2>&1; then
            apk add --no-cache unzip || true
        elif command -v pacman >/dev/null 2>&1; then
            pacman -Sy --noconfirm unzip || true
        fi
    fi

    if command -v unzip >/dev/null 2>&1; then
        unzip -oq "${archive}" -d "${dest}"
        return 0
    fi
    if command -v python3 >/dev/null 2>&1; then
        python3 -m zipfile -e "${archive}" "${dest}"
        return 0
    fi
    if command -v tar >/dev/null 2>&1 && tar -xf "${archive}" -C "${dest}" 2>/dev/null; then
        return 0
    fi
    die "No zip extractor found (tried unzip, python3, tar)."
}

generate_encrypt_key() {
    if command -v openssl >/dev/null 2>&1; then
        openssl rand -hex 16
    else
        head -c 16 /dev/urandom | od -An -tx1 | tr -d ' \n'
    fi
}

warn_if_port_53_occupied() {
    local occupied=""
    if command -v ss >/dev/null 2>&1; then
        occupied="$(ss -Hulnp 2>/dev/null | grep -E '[:.]53[[:space:]]' || true)"
    fi
    if [[ -n "${occupied}" ]] && ! printf '%s\n' "${occupied}" | grep -q 'masterdnsvpn-server'; then
        cat >&2 <<'EOF'
WARNING: UDP port 53 appears to be in use by another process (often systemd-resolved).
If masterdns-server fails to bind port 53, disable the local stub listener and restart:

  sudo mkdir -p /etc/systemd/resolved.conf.d
  printf '[Resolve]\nDNSStubListener=no\n' | sudo tee /etc/systemd/resolved.conf.d/disable-stub.conf
  sudo systemctl restart systemd-resolved
  sudo systemctl restart masterdns-server.service
EOF
    fi
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --mode)
            [[ $# -ge 2 ]] || die "--mode requires a value (systemd or docker)"
            MODE="$2"
            shift 2
            ;;
        --tunnel)
            [[ $# -ge 2 ]] || die "--tunnel requires a value (socks5 or tcp)"
            TUNNEL="$2"
            shift 2
            ;;
        --dir)
            [[ $# -ge 2 ]] || die "--dir requires a path"
            MEWSER_DIR="$2"
            shift 2
            ;;
        --bind)
            [[ $# -ge 2 ]] || die "--bind requires an address (e.g. 127.0.0.1:4040)"
            BIND_ADDR="$2"
            BIND_EXPLICIT=1
            shift 2
            ;;
        --from-source)
            FROM_SOURCE=1
            shift
            ;;
        --tls-domain)
            [[ $# -ge 2 ]] || die "--tls-domain requires a domain name (e.g. gw.example.com)"
            TLS_DOMAIN="$2"
            shift 2
            ;;
        --with-masterdns)
            WITH_MASTERDNS=1
            shift
            ;;
        --domain)
            [[ $# -ge 2 ]] || die "--domain requires a delegated NS subdomain (e.g. t.example.com)"
            MASTERDNS_DOMAIN="$2"
            shift 2
            ;;
        --encryption-method)
            [[ $# -ge 2 ]] || die "--encryption-method requires a value between 0 and 5"
            ENCRYPTION_METHOD="$2"
            shift 2
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            die "Unknown option: $1 (use --help for usage)"
            ;;
    esac
done

[[ "${EUID}" -eq 0 ]] || die "This installer must run as root. Re-run with sudo."
[[ -n "${MEWSER_DIR}" ]] || die "--dir cannot be empty."
[[ -n "${BIND_ADDR}" ]] || die "--bind cannot be empty."

if [[ -n "${TLS_DOMAIN}" ]]; then
    validate_domain "${TLS_DOMAIN}" "--tls-domain"
fi

if [[ -z "${MODE}" ]]; then
    if [[ -r /dev/tty && -w /dev/tty ]]; then
        printf '%s\n' \
            "Select Mewser Gateway installation mode:" \
            "  [1] Native systemd binary (no Docker, ~15MB RAM, DuckDuckGo search) [default]" \
            "  [2] Docker Compose (mewser-gateway + SearXNG multi-engine search)" \
            >/dev/tty
        printf 'Enter choice [1]: ' >/dev/tty
        CHOICE=""
        read -r CHOICE </dev/tty || CHOICE=""
        case "${CHOICE}" in
            ""|1|systemd) MODE="systemd" ;;
            2|docker) MODE="docker" ;;
            *) die "Invalid selection '${CHOICE}'. Expected 1 (systemd) or 2 (docker)." ;;
        esac
    else
        echo "No interactive TTY detected; defaulting to 'systemd' mode."
        MODE="systemd"
    fi
fi

case "${MODE}" in
    systemd|docker) ;;
    *) die "Invalid --mode '${MODE}'. Expected 'systemd' or 'docker'." ;;
esac

if [[ -n "${TLS_DOMAIN}" && "${WITH_MASTERDNS}" -eq 0 ]]; then
    if [[ "${TUNNEL}" == "socks5" ]] && [[ "${BIND_EXPLICIT}" -eq 1 ]] && ! is_loopback_bind "${BIND_ADDR}"; then
        die "Cannot combine --tls-domain with non-loopback --tunnel socks5. Use --tunnel tcp or omit --bind."
    fi
    TUNNEL="tcp"
    if [[ "${BIND_EXPLICIT}" -eq 1 ]] && ! is_loopback_bind "${BIND_ADDR}"; then
        die "--tls-domain requires a loopback --bind address (e.g. 127.0.0.1:4040) so port 4040 stays private."
    fi
    if [[ "${BIND_EXPLICIT}" -eq 0 ]]; then
        BIND_ADDR="127.0.0.1:4040"
    fi
fi

if [[ -z "${TUNNEL}" ]]; then
    if [[ "${BIND_EXPLICIT}" -eq 1 ]] && is_loopback_bind "${BIND_ADDR}"; then
        TUNNEL="tcp"
    elif [[ "${BIND_EXPLICIT}" -eq 0 && -r /dev/tty && -w /dev/tty ]]; then
        printf '%s\n' \
            "Select MasterDNS server tunnel mode:" \
            "  [1] Fixed-TCP (binds gateway to 127.0.0.1:4040, no firewall changes needed) [default]" \
            "  [2] SOCKS5 (binds gateway to VPS IPv4, firewall-locked to loopback \`lo\` only)" \
            >/dev/tty
        printf 'Enter choice [1]: ' >/dev/tty
        TUNNEL_CHOICE=""
        read -r TUNNEL_CHOICE </dev/tty || TUNNEL_CHOICE=""
        case "${TUNNEL_CHOICE}" in
            ""|1|tcp|TCP|fixed-tcp) TUNNEL="tcp" ;;
            2|socks5|SOCKS5) TUNNEL="socks5" ;;
            *) die "Invalid selection '${TUNNEL_CHOICE}'. Expected 1 (tcp) or 2 (socks5)." ;;
        esac
    else
        echo "Defaulting tunnel mode to 'tcp'."
        TUNNEL="tcp"
    fi
fi

case "${TUNNEL}" in
    socks5|tcp) ;;
    *) die "Invalid --tunnel '${TUNNEL}'. Expected 'socks5' or 'tcp'." ;;
esac

if [[ "${TUNNEL}" == "socks5" && "${BIND_EXPLICIT}" -eq 1 ]] && is_loopback_bind "${BIND_ADDR}"; then
    die "Cannot combine --tunnel socks5 with loopback --bind '${BIND_ADDR}'; MasterDnsVPN blocks SOCKS5 targets on loopback. Use --tunnel tcp or pass a non-loopback --bind <SERVER_IP>:4040."
fi

if [[ -n "${TLS_DOMAIN}" && "${TUNNEL}" == "socks5" ]]; then
    die "Cannot combine --tls-domain with --tunnel socks5 (loopback gateway required for Caddy TLS). Use --tunnel tcp or omit --tls-domain."
fi

if [[ "${TUNNEL}" == "socks5" && "${BIND_EXPLICIT}" -eq 0 ]]; then
    PRIMARY_IP="$(detect_primary_ipv4)"
    [[ -n "${PRIMARY_IP}" ]] || die "Could not auto-detect primary VPS IPv4. Re-run with --bind <SERVER_IP>:4040."
    BIND_ADDR="${PRIMARY_IP}:4040"
elif [[ "${TUNNEL}" == "tcp" && "${BIND_EXPLICIT}" -eq 0 ]]; then
    BIND_ADDR="127.0.0.1:4040"
fi

BIND_PORT="${BIND_ADDR##*:}"
[[ "${BIND_PORT}" =~ ^[0-9]+$ ]] && (( BIND_PORT >= 1 && BIND_PORT <= 65535 )) \
    || die "Could not parse valid port from bind address '${BIND_ADDR}'."

TUNNEL_LABEL="Fixed-TCP"
if [[ "${TUNNEL}" == "socks5" ]]; then
    TUNNEL_LABEL="SOCKS5"
    require_cmd iptables
fi

if [[ "${WITH_MASTERDNS}" -eq 1 ]]; then
    require_cmd systemctl
    [[ -n "${MASTERDNS_DOMAIN}" ]] || die "--domain is required when --with-masterdns is enabled."
    validate_domain "${MASTERDNS_DOMAIN}" "--domain"
    [[ "${ENCRYPTION_METHOD}" =~ ^[0-5]$ ]] \
        || die "Invalid --encryption-method '${ENCRYPTION_METHOD}'. Expected an integer 0..5."
fi

require_cmd curl
require_cmd openssl

HEALTH_ADDR="${BIND_ADDR}"
PUBLIC_ENDPOINT="${HEALTH_ADDR}"
if [[ -n "${TLS_DOMAIN}" ]]; then
    PUBLIC_ENDPOINT="https://${TLS_DOMAIN}"
fi
AUTH_TOKEN=""

if [[ "${MODE}" == "systemd" ]]; then
    echo "==> Installing mewser-gateway in native systemd mode..."
    require_cmd systemctl

    if command -v docker >/dev/null 2>&1 && [[ -f "${MEWSER_DIR}/deploy/gateway/docker-compose.yml" ]]; then
        if docker compose -f "${MEWSER_DIR}/deploy/gateway/docker-compose.yml" ps -q 2>/dev/null | grep -q .; then
            echo "==> Stopping existing Docker Compose gateway stack..."
            docker compose -f "${MEWSER_DIR}/deploy/gateway/docker-compose.yml" down
        fi
    fi

    if systemctl is-active --quiet mewser-gateway.service 2>/dev/null; then
        echo "==> Stopping existing mewser-gateway.service..."
        systemctl stop mewser-gateway.service
    fi

    if [[ "${FROM_SOURCE}" -eq 1 ]]; then
        build_gateway_from_source
    elif ! install_prebuilt_gateway; then
        build_gateway_from_source
    fi

    if ! id -u mewser >/dev/null 2>&1; then
        useradd --system --no-create-home --shell /usr/sbin/nologin mewser
    fi

    ENV_FILE="/etc/mewser/gateway.env"
    mkdir -p /etc/mewser
    if AUTH_TOKEN="$(read_env_token "${ENV_FILE}")"; then
        echo "==> Preserving existing MEWSER_GATEWAY_AUTH_TOKEN from ${ENV_FILE}."
    else
        AUTH_TOKEN="$(openssl rand -hex 32)"
        echo "==> Generated new MEWSER_GATEWAY_AUTH_TOKEN."
    fi

    EXISTING_SEARXNG_LINE=""
    if [[ -f "${ENV_FILE}" ]]; then
        EXISTING_SEARXNG_LINE="$(grep -E '^MEWSER_SEARXNG_URL=' "${ENV_FILE}" | head -n1 || true)"
    fi

    {
        echo "MEWSER_GATEWAY_BIND=${BIND_ADDR}"
        echo "MEWSER_GATEWAY_AUTH_TOKEN=${AUTH_TOKEN}"
        if [[ -n "${EXISTING_SEARXNG_LINE}" ]]; then
            echo "${EXISTING_SEARXNG_LINE}"
        else
            echo "# MEWSER_SEARXNG_URL=http://127.0.0.1:8080"
        fi
    } > "${ENV_FILE}"
    chown root:mewser "${ENV_FILE}"
    chmod 0640 "${ENV_FILE}"

    EXEC_START_PRE_LINE=""
    if [[ "${TUNNEL}" == "socks5" ]]; then
        echo "==> Configuring loopback-only iptables lock for port ${BIND_PORT}..."
        write_firewall_helper "INPUT" "${BIND_PORT}"
        "${FIREWALL_HELPER}"
        EXEC_START_PRE_LINE="ExecStartPre=+${FIREWALL_HELPER}"
    fi

    cat > /etc/systemd/system/mewser-gateway.service <<EOF
[Unit]
Description=Mewser Gateway
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=mewser
Group=mewser
EnvironmentFile=/etc/mewser/gateway.env
${EXEC_START_PRE_LINE}
ExecStart=/usr/local/bin/mewser-gateway
Restart=on-failure
RestartSec=3
NoNewPrivileges=true
ProtectSystem=strict
PrivateTmp=true

[Install]
WantedBy=multi-user.target
EOF

    systemctl daemon-reload
    systemctl enable --now mewser-gateway.service
else
    echo "==> Installing mewser-gateway in Docker Compose mode..."
    command -v docker >/dev/null 2>&1 || die "Docker is not installed. Install Docker Engine + Compose plugin (https://docs.docker.com/engine/install/) or use --mode systemd."
    docker compose version >/dev/null 2>&1 || die "Docker Compose v2 plugin not found. Install docker-compose-plugin or use --mode systemd."

    sync_repo

    if command -v systemctl >/dev/null 2>&1; then
        if systemctl is-active --quiet mewser-gateway.service 2>/dev/null || systemctl is-enabled --quiet mewser-gateway.service 2>/dev/null; then
            echo "==> Stopping and disabling existing mewser-gateway.service..."
            systemctl disable --now mewser-gateway.service
        fi
    fi

    COMPOSE_DIR="${MEWSER_DIR}/deploy/gateway"
    ENV_FILE="${COMPOSE_DIR}/.env"
    if AUTH_TOKEN="$(read_env_token "${ENV_FILE}")"; then
        echo "==> Preserving existing MEWSER_GATEWAY_AUTH_TOKEN from ${ENV_FILE}."
    else
        AUTH_TOKEN="$(openssl rand -hex 32)"
        echo "==> Generated new MEWSER_GATEWAY_AUTH_TOKEN."
    fi
    {
        printf 'MEWSER_GATEWAY_AUTH_TOKEN=%s\n' "${AUTH_TOKEN}"
        printf 'MEWSER_BIND_ADDR=%s\n' "${BIND_ADDR}"
    } > "${ENV_FILE}"
    chmod 600 "${ENV_FILE}"

    if [[ "${TUNNEL}" == "socks5" ]]; then
        echo "==> Configuring DOCKER-USER loopback-only iptables lock for port ${BIND_PORT}..."
        write_firewall_helper "DOCKER-USER" "${BIND_PORT}"
        "${FIREWALL_HELPER}"
        if command -v systemctl >/dev/null 2>&1; then
            cat > /etc/systemd/system/mewser-gateway-firewall.service <<EOF
[Unit]
Description=Mewser Gateway DOCKER-USER loopback firewall lock
After=docker.service
Wants=docker.service

[Service]
Type=oneshot
ExecStart=${FIREWALL_HELPER}
RemainAfterExit=yes

[Install]
WantedBy=multi-user.target
EOF
            systemctl daemon-reload
            systemctl enable mewser-gateway-firewall.service
        fi
    fi

    SEARXNG_CFG="${COMPOSE_DIR}/searxng/settings.yml"
    if [[ -f "${SEARXNG_CFG}" ]] && grep -q 'replace-with-strong-random-searxng-secret' "${SEARXNG_CFG}"; then
        SEARXNG_SECRET="$(openssl rand -hex 32)"
        sed -i "s|replace-with-strong-random-searxng-secret|${SEARXNG_SECRET}|g" "${SEARXNG_CFG}"
        echo "==> Generated random SearXNG secret_key in ${SEARXNG_CFG}."
    fi

    (
        cd "${COMPOSE_DIR}"
        docker compose up -d --build
    )
fi

echo "==> Waiting for health check at http://${HEALTH_ADDR}/health..."
HEALTHY=0
for _ in $(seq 1 30); do
    if curl -fsS --max-time 2 "http://${HEALTH_ADDR}/health" >/dev/null 2>&1; then
        HEALTHY=1
        break
    fi
    sleep 1
done

if [[ "${HEALTHY}" -ne 1 ]]; then
    die "Health check failed at http://${HEALTH_ADDR}/health after 30s."
fi

if [[ -n "${TLS_DOMAIN}" ]]; then
    install_caddy_and_configure_tls "${TLS_DOMAIN}" "${BIND_PORT}"
fi

MASTERDNS_ENC_KEY=""
MASTERDNS_START_OK=1
if [[ "${WITH_MASTERDNS}" -eq 1 ]]; then
    echo "==> Installing MasterDnsVPN server into ${MASTERDNS_DIR}..."
    HOST_ARCH="$(uname -m)"
    case "${HOST_ARCH}" in
        x86_64|amd64) MDNS_ARCH="AMD64" ;;
        aarch64|arm64) MDNS_ARCH="ARM64" ;;
        *) die "Unsupported architecture '${HOST_ARCH}' for MasterDnsVPN server." ;;
    esac

    MDNS_URL="https://github.com/masterking32/MasterDnsVPN/releases/latest/download/MasterDnsVPN_Server_Linux_${MDNS_ARCH}.zip"
    MDNS_TMP="$(make_tmp_dir)"
    MDNS_ZIP="${MDNS_TMP}/server.zip"
    MDNS_EXTRACT="${MDNS_TMP}/extract"
    mkdir -p "${MDNS_EXTRACT}" "${MASTERDNS_DIR}"

    echo "==> Downloading ${MDNS_URL}..."
    curl -fL -o "${MDNS_ZIP}" "${MDNS_URL}"
    extract_zip_archive "${MDNS_ZIP}" "${MDNS_EXTRACT}"

    if systemctl is-active --quiet masterdns-server.service 2>/dev/null; then
        systemctl stop masterdns-server.service
    fi

    MDNS_BIN="$(find "${MDNS_EXTRACT}" -type f \( -name 'MasterDnsVPN_Server_Linux_*' -o -name 'masterdnsvpn-server' \) ! -name '*.toml*' ! -name '*.txt' ! -name '*.md' | head -n1 || true)"
    [[ -n "${MDNS_BIN}" ]] || die "Could not locate MasterDnsVPN server binary inside downloaded archive."
    install -m 0755 "${MDNS_BIN}" "${MASTERDNS_DIR}/masterdnsvpn-server"

    MDNS_CFG="${MASTERDNS_DIR}/server_config.toml"
    if [[ ! -f "${MDNS_CFG}" ]]; then
        MDNS_SAMPLE="$(find "${MDNS_EXTRACT}" -type f -name 'server_config.toml*' | head -n1 || true)"
        if [[ -n "${MDNS_SAMPLE}" ]]; then
            cp "${MDNS_SAMPLE}" "${MDNS_CFG}"
        else
            curl -fsSL "https://raw.githubusercontent.com/masterking32/MasterDnsVPN/main/server_config.toml.simple" -o "${MDNS_CFG}"
        fi
    fi

    KEY_FILE="${MASTERDNS_DIR}/encrypt_key.txt"
    if [[ -s "${KEY_FILE}" ]]; then
        echo "==> Preserving existing MasterDnsVPN key in ${KEY_FILE}."
    else
        generate_encrypt_key > "${KEY_FILE}"
        chmod 600 "${KEY_FILE}"
        echo "==> Generated new MasterDnsVPN key at ${KEY_FILE} (mode 600)."
    fi
    MASTERDNS_ENC_KEY="$(tr -d '[:space:]' < "${KEY_FILE}")"

    set_toml_kv "${MDNS_CFG}" "DOMAIN" "[\"${MASTERDNS_DOMAIN}\"]"
    set_toml_kv "${MDNS_CFG}" "DATA_ENCRYPTION_METHOD" "${ENCRYPTION_METHOD}"
    set_toml_kv "${MDNS_CFG}" "ENCRYPTION_KEY_FILE" "\"encrypt_key.txt\""
    set_toml_kv "${MDNS_CFG}" "USE_EXTERNAL_SOCKS5" "false"
    if [[ "${TUNNEL}" == "tcp" ]]; then
        set_toml_kv "${MDNS_CFG}" "PROTOCOL_TYPE" "\"TCP\""
        set_toml_kv "${MDNS_CFG}" "FORWARD_IP" "\"127.0.0.1\""
        set_toml_kv "${MDNS_CFG}" "FORWARD_PORT" "${BIND_PORT}"
    else
        set_toml_kv "${MDNS_CFG}" "PROTOCOL_TYPE" "\"SOCKS5\""
        set_toml_kv "${MDNS_CFG}" "FORWARD_IP" "\"\""
        set_toml_kv "${MDNS_CFG}" "FORWARD_PORT" "0"
    fi

    warn_if_port_53_occupied

    cat > /etc/systemd/system/masterdns-server.service <<EOF
[Unit]
Description=MasterDnsVPN Server
After=network-online.target mewser-gateway.service
Wants=network-online.target

[Service]
Type=simple
WorkingDirectory=${MASTERDNS_DIR}
ExecStart=${MASTERDNS_DIR}/masterdnsvpn-server -config ${MASTERDNS_DIR}/server_config.toml
Restart=on-failure
RestartSec=3

[Install]
WantedBy=multi-user.target
EOF

    systemctl daemon-reload
    if ! systemctl enable --now masterdns-server.service; then
        MASTERDNS_START_OK=0
        echo "WARNING: masterdns-server.service failed to start. Check: journalctl -u masterdns-server.service -n 50" >&2
    fi
fi

build_share_uri() {
    local json=""
    if command -v python3 >/dev/null 2>&1; then
        json="$(
            WITH_MASTERDNS="${WITH_MASTERDNS}" \
            MASTERDNS_DOMAIN="${MASTERDNS_DOMAIN:-}" \
            ENCRYPTION_METHOD="${ENCRYPTION_METHOD:-1}" \
            MASTERDNS_ENC_KEY="${MASTERDNS_ENC_KEY:-}" \
            TUNNEL="${TUNNEL}" \
            BIND_PORT="${BIND_PORT}" \
            PUBLIC_ENDPOINT="${PUBLIC_ENDPOINT}" \
            TLS_DOMAIN="${TLS_DOMAIN:-}" \
            AUTH_TOKEN="${AUTH_TOKEN:-}" \
            python3 - <<'PY'
import base64, json, os

with_mdns = os.environ["WITH_MASTERDNS"] == "1"
tunnel = os.environ["TUNNEL"]
public_endpoint = os.environ["PUBLIC_ENDPOINT"]
tls_domain = os.environ.get("TLS_DOMAIN", "").strip()
bind_port = int(os.environ["BIND_PORT"])
auth_token = os.environ.get("AUTH_TOKEN", "").strip()

if with_mdns:
    domain = os.environ["MASTERDNS_DOMAIN"]
    if tunnel == "tcp":
        transport = {"type": "fixed_tcp", "endpoint": f"127.0.0.1:{bind_port}"}
    else:
        transport = {
            "type": "socks5",
            "proxy_addr": "127.0.0.1:1080",
            "gateway_endpoint": public_endpoint,
        }
    payload = {
        "name": domain,
        "backend": {
            "type": "master_dns",
            "domain": domain,
            "resolvers": ["1.1.1.1:53", "8.8.8.8:53"],
            "encryption_method": int(os.environ["ENCRYPTION_METHOD"]),
            "encryption_key": os.environ["MASTERDNS_ENC_KEY"],
            "transport": transport,
        },
    }
else:
    gw_url = public_endpoint if tls_domain else f"http://{public_endpoint}"
    label = tls_domain if tls_domain else f"Gateway ({public_endpoint})"
    payload = {
        "name": label,
        "backend": {
            "type": "direct",
            "gateway_endpoint": gw_url,
        },
    }

if auth_token:
    payload["gateway_auth_token"] = auth_token

raw = json.dumps(payload, separators=(",", ":")).encode("utf-8")
b64 = base64.urlsafe_b64encode(raw).decode("ascii").rstrip("=")
print(f"mewser://v1/{b64}")
PY
        )"
        printf '%s\n' "${json}"
        return 0
    fi

    json_escape() {
        local s="$1"
        s="${s//\\/\\\\}"
        s="${s//\"/\\\"}"
        s="${s//$'\n'/\\n}"
        s="${s//$'\r'/\\r}"
        s="${s//$'\t'/\\t}"
        printf '%s' "${s}"
    }

    local tok_part=""
    if [[ -n "${AUTH_TOKEN:-}" ]]; then
        tok_part=",\"gateway_auth_token\":\"$(json_escape "${AUTH_TOKEN}")\""
    fi

    if [[ "${WITH_MASTERDNS}" -eq 1 ]]; then
        local dom_esc key_esc transport_json
        dom_esc="$(json_escape "${MASTERDNS_DOMAIN}")"
        key_esc="$(json_escape "${MASTERDNS_ENC_KEY}")"
        if [[ "${TUNNEL}" == "tcp" ]]; then
            transport_json="{\"type\":\"fixed_tcp\",\"endpoint\":\"127.0.0.1:${BIND_PORT}\"}"
        else
            transport_json="{\"type\":\"socks5\",\"proxy_addr\":\"127.0.0.1:1080\",\"gateway_endpoint\":\"$(json_escape "${PUBLIC_ENDPOINT}")\"}"
        fi
        json="{\"name\":\"${dom_esc}\",\"backend\":{\"type\":\"master_dns\",\"domain\":\"${dom_esc}\",\"resolvers\":[\"1.1.1.1:53\",\"8.8.8.8:53\"],\"encryption_method\":${ENCRYPTION_METHOD},\"encryption_key\":\"${key_esc}\",\"transport\":${transport_json}}${tok_part}}"
    else
        local gw_url label addr_esc
        if [[ -n "${TLS_DOMAIN}" ]]; then
            gw_url="$(json_escape "${PUBLIC_ENDPOINT}")"
            label="$(json_escape "${TLS_DOMAIN}")"
        else
            addr_esc="$(json_escape "${PUBLIC_ENDPOINT}")"
            gw_url="http://${addr_esc}"
            label="Gateway (${addr_esc})"
        fi
        json="{\"name\":\"${label}\",\"backend\":{\"type\":\"direct\",\"gateway_endpoint\":\"${gw_url}\"}${tok_part}}"
    fi

    local b64
    b64="$(printf '%s' "${json}" | base64 | tr -d '\r\n' | tr '+/' '-_' | tr -d '=')"
    printf 'mewser://v1/%s\n' "${b64}"
}

SHARE_URI="$(build_share_uri)"

if [[ "${WITH_MASTERDNS}" -eq 1 ]]; then
    CLIENT_TRANSPORT="SOCKS5"
    if [[ "${TUNNEL}" == "tcp" ]]; then
        CLIENT_TRANSPORT="Fixed TCP"
    fi
    cat <<EOF

====================================================================
  Mewser Client Settings (Full Stack)
====================================================================
  Tunnel Domain:     ${MASTERDNS_DOMAIN}
  Encryption Method: ${ENCRYPTION_METHOD}
  Encryption Key:    ${MASTERDNS_ENC_KEY}
  Transport Mode:    ${CLIENT_TRANSPORT}
  Gateway Endpoint:  ${PUBLIC_ENDPOINT}
  Gateway Auth Token:${AUTH_TOKEN:+ ${AUTH_TOKEN}}

  Import Link (paste in Mewser Settings -> Import mewser:// Link):
    ${SHARE_URI}
EOF
    if [[ "${MASTERDNS_START_OK}" -ne 1 ]]; then
        echo "  NOTE: masterdns-server.service did not start cleanly (see warning above)."
    fi
else
    cat <<EOF

====================================================================
  Mewser Gateway is running
====================================================================
  Mode:             ${MODE}
  Tunnel Mode:      ${TUNNEL_LABEL}
  Gateway Endpoint: ${PUBLIC_ENDPOINT}
  Auth Token:       ${AUTH_TOKEN}

  Import Link (paste in Mewser Settings -> Import mewser:// Link):
    ${SHARE_URI}

  Paste the Import Link above into Mewser's /settings page to
  configure this server in one click.
EOF
fi

if [[ -n "${TLS_DOMAIN}" ]]; then
    cat <<'EOF'

  HTTPS / Firewall Reminder:
    Allow HTTP/HTTPS for Caddy TLS certificates and keep 4040/tcp closed:
      sudo ufw allow 80,443/tcp
EOF
fi

if [[ "${MODE}" == "systemd" ]]; then
    cat <<'EOF'

  Management Commands:
    Status:  sudo systemctl status mewser-gateway.service
    Logs:    sudo journalctl -u mewser-gateway.service -f
    Restart: sudo systemctl restart mewser-gateway.service
    Stop:    sudo systemctl stop mewser-gateway.service
EOF
else
    cat <<EOF

  Management Commands:
    Status:  cd ${MEWSER_DIR}/deploy/gateway && docker compose ps
    Logs:    cd ${MEWSER_DIR}/deploy/gateway && docker compose logs -f
    Restart: cd ${MEWSER_DIR}/deploy/gateway && docker compose restart
    Stop:    cd ${MEWSER_DIR}/deploy/gateway && docker compose down
EOF
fi
if [[ -n "${TLS_DOMAIN}" ]]; then
    cat <<'EOF'
    Caddy Status: sudo systemctl status caddy.service
    Caddy Logs:   sudo journalctl -u caddy.service -f
EOF
fi
if [[ "${WITH_MASTERDNS}" -eq 1 ]]; then
    cat <<'EOF'
    MDNS Status: sudo systemctl status masterdns-server.service
    MDNS Logs:   sudo journalctl -u masterdns-server.service -f
EOF
fi
echo "===================================================================="
