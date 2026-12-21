#!/usr/bin/env bash
set -euo pipefail

REPO_URL="https://github.com/arshiacomplus/Mewser.git"
MEWSER_DIR="/opt/mewser"
BIND_ADDR="127.0.0.1:4040"
MODE=""

usage() {
    cat <<'EOF'
Usage: install-gateway.sh [OPTIONS]

Options:
  --mode <systemd|docker>  Installation mode (default: interactive prompt, defaults to systemd)
  --dir <path>             Repository directory (default: /opt/mewser)
  --bind <addr>            Bind address for native systemd mode (default: 127.0.0.1:4040)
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

while [[ $# -gt 0 ]]; do
    case "$1" in
        --mode)
            [[ $# -ge 2 ]] || die "--mode requires a value (systemd or docker)"
            MODE="$2"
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

    cat > /etc/systemd/system/mewser-gateway.service <<'EOF'
[Unit]
Description=Mewser Gateway v2
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=mewser
Group=mewser
EnvironmentFile=/etc/mewser/gateway.env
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

    if [[ "${BIND_ADDR}" != "127.0.0.1:4040" ]]; then
        echo "WARNING: docker-compose.yml binds host port 127.0.0.1:4040; ignoring --bind ${BIND_ADDR}." >&2
        HEALTH_ADDR="127.0.0.1:4040"
    fi

    COMPOSE_DIR="${MEWSER_DIR}/deploy/gateway"
    ENV_FILE="${COMPOSE_DIR}/.env"
    if AUTH_TOKEN="$(read_env_token "${ENV_FILE}")"; then
        echo "==> Preserving existing MEWSER_GATEWAY_AUTH_TOKEN from ${ENV_FILE}."
    else
        AUTH_TOKEN="$(openssl rand -hex 32)"
        printf 'MEWSER_GATEWAY_AUTH_TOKEN=%s\n' "${AUTH_TOKEN}" > "${ENV_FILE}"
        chmod 600 "${ENV_FILE}"
        echo "==> Generated ${ENV_FILE} with mode 600."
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
  Mode:        ${MODE}
  Listen Addr: http://${HEALTH_ADDR}
  Auth Token:  ${AUTH_TOKEN}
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
