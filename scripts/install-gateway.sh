#!/usr/bin/env bash
set -euo pipefail

REPO_URL="https://github.com/arshiacomplus/Mewser.git"
MEWSER_DIR="/opt/mewser"
BIND_ADDR="127.0.0.1:4040"
BIND_EXPLICIT=0
MODE=""
TUNNEL=""
FIREWALL_HELPER="/usr/local/sbin/mewser-gateway-firewall.sh"

usage() {
    cat <<'EOF'
Usage: install-gateway.sh [OPTIONS]

Options:
  --mode <systemd|docker>  Installation mode (default: interactive prompt, defaults to systemd)
  --tunnel <socks5|tcp>    MasterDNS tunnel mode (default: interactive prompt, defaults to socks5)
  --dir <path>             Repository directory (default: /opt/mewser)
  --bind <addr>            Override gateway bind address (e.g. 203.0.113.10:4040 or 127.0.0.1:4040)
  -h, --help               Show this help message
EOF
}

die() {
    echo "ERROR: $*" >&2
    exit 1
}

require_cmd() {
    command -v "$1" >/dev/null 2>&1 || die "Required command '$1' not found. Please install it first."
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

if [[ -z "${TUNNEL}" ]]; then
    if [[ "${BIND_EXPLICIT}" -eq 1 && ( "${BIND_ADDR}" == 127.0.0.1:* || "${BIND_ADDR}" == localhost:* ) ]]; then
        TUNNEL="tcp"
    elif [[ "${BIND_EXPLICIT}" -eq 0 && -r /dev/tty && -w /dev/tty ]]; then
        printf '%s\n' \
            "Select MasterDNS server tunnel mode:" \
            "  [1] SOCKS5 (binds gateway to VPS IPv4, firewall-locked to loopback \`lo\` only) [default]" \
            "  [2] Fixed-TCP (binds gateway to 127.0.0.1:4040, no firewall changes needed)" \
            >/dev/tty
        printf 'Enter choice [1]: ' >/dev/tty
        TUNNEL_CHOICE=""
        read -r TUNNEL_CHOICE </dev/tty || TUNNEL_CHOICE=""
        case "${TUNNEL_CHOICE}" in
            ""|1|socks5|SOCKS5) TUNNEL="socks5" ;;
            2|tcp|TCP|fixed-tcp) TUNNEL="tcp" ;;
            *) die "Invalid selection '${TUNNEL_CHOICE}'. Expected 1 (socks5) or 2 (tcp)." ;;
        esac
    else
        echo "Defaulting tunnel mode to 'socks5'."
        TUNNEL="socks5"
    fi
fi

case "${TUNNEL}" in
    socks5|tcp) ;;
    *) die "Invalid --tunnel '${TUNNEL}'. Expected 'socks5' or 'tcp'." ;;
esac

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

require_cmd git
require_cmd curl
require_cmd openssl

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

HEALTH_ADDR="${BIND_ADDR}"
AUTH_TOKEN=""

if [[ "${MODE}" == "systemd" ]]; then
    echo "==> Installing mewser-gateway in native systemd mode..."
    require_cmd systemctl

    # Stop any running Docker Compose stack so 127.0.0.1:4040 is free.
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

    # Locate or install minimal Rust toolchain.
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
        die "C compiler (cc/gcc) not found. Install build-essential (Debian/Ubuntu) or equivalent and re-run."
    fi

    echo "==> Building release binary (this may take a few minutes on small VPS instances)..."
    (
        cd "${MEWSER_DIR}"
        cargo build --release --locked -p mewser-gateway
    )
    install -m 0755 "${MEWSER_DIR}/target/release/mewser-gateway" /usr/local/bin/mewser-gateway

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
Description=Mewser Gateway v2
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

cat <<EOF

====================================================================
  Mewser Gateway v2 is running
====================================================================
  Mode:             ${MODE}
  Tunnel Mode:      ${TUNNEL_LABEL}
  Gateway Endpoint: ${HEALTH_ADDR}
  Auth Token:       ${AUTH_TOKEN}

  Paste the Tunnel Mode, Gateway Endpoint, and Auth Token above
  into Mewser's /settings page.
EOF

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
echo "===================================================================="
