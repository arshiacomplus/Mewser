#!/usr/bin/env bash
set -euo pipefail

REPO="masterking32/MasterDnsVPN"
API_URL="https://api.github.com/repos/${REPO}/releases/latest"
OUT_PATH=""
TARGET_TRIPLE=""
ANDROID_MODE=0

usage() {
    cat <<'EOF'
Usage: fetch-masterdns.sh [OPTIONS]

Downloads the latest MasterDnsVPN Go client binary for this host (or a target triple / Android arm64).

Options:
  --target <triple>  Override Rust target triple (e.g. x86_64-unknown-linux-gnu,
                     aarch64-unknown-linux-gnu, x86_64-pc-windows-msvc,
                     aarch64-apple-darwin, x86_64-apple-darwin)
  --out <path>       Destination binary path
                     (default: ${XDG_DATA_HOME:-$HOME/.local/share}/mewser/bin/masterdns-client)
  --android          Download Termux ARM64 client into
                     android/app/src/main/jniLibs/arm64-v8a/libmasterdns.so
  -h, --help         Show this help message
EOF
}

die() {
    echo "ERROR: $*" >&2
    exit 1
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --target)
            [[ $# -ge 2 ]] || die "--target requires a Rust target triple"
            TARGET_TRIPLE="$2"
            shift 2
            ;;
        --out)
            [[ $# -ge 2 ]] || die "--out requires a path"
            OUT_PATH="$2"
            shift 2
            ;;
        --android)
            ANDROID_MODE=1
            shift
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

command -v curl >/dev/null 2>&1 || die "curl is required."

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DEFAULT_BIN_NAME="masterdns-client"
IS_CROSS=0

if [[ "${ANDROID_MODE}" -eq 1 ]]; then
    ASSET_NAME="MasterDnsVPN_Client_Termux_ARM64.tar.gz"
    IS_CROSS=1
    if [[ -z "${OUT_PATH}" ]]; then
        OUT_PATH="${REPO_ROOT}/android/app/src/main/jniLibs/arm64-v8a/libmasterdns.so"
    fi
    echo "Note: upstream publishes Termux_ARM64 client (no separate Android NDK asset)."
elif [[ -n "${TARGET_TRIPLE}" ]]; then
    IS_CROSS=1
    case "${TARGET_TRIPLE}" in
        x86_64-unknown-linux-gnu) ASSET_NAME="MasterDnsVPN_Client_Linux_AMD64.tar.gz" ;;
        aarch64-unknown-linux-gnu) ASSET_NAME="MasterDnsVPN_Client_Linux_ARM64.tar.gz" ;;
        x86_64-pc-windows-msvc)
            ASSET_NAME="MasterDnsVPN_Client_Windows_AMD64.zip"
            DEFAULT_BIN_NAME="masterdns-client.exe"
            ;;
        aarch64-apple-darwin) ASSET_NAME="MasterDnsVPN_Client_MacOS_ARM64.tar.gz" ;;
        x86_64-apple-darwin) ASSET_NAME="MasterDnsVPN_Client_MacOS_AMD64.tar.gz" ;;
        *) die "Unsupported --target: ${TARGET_TRIPLE}" ;;
    esac
    if [[ -z "${OUT_PATH}" ]]; then
        OUT_PATH="${XDG_DATA_HOME:-${HOME}/.local/share}/mewser/bin/${DEFAULT_BIN_NAME}"
    fi
else
    OS="$(uname -s)"
    ARCH="$(uname -m)"
    case "${OS}:${ARCH}" in
        Linux:x86_64|Linux:amd64) ASSET_NAME="MasterDnsVPN_Client_Linux_AMD64.tar.gz" ;;
        Linux:aarch64|Linux:arm64) ASSET_NAME="MasterDnsVPN_Client_Linux_ARM64.tar.gz" ;;
        Darwin:x86_64) ASSET_NAME="MasterDnsVPN_Client_MacOS_AMD64.tar.gz" ;;
        Darwin:arm64) ASSET_NAME="MasterDnsVPN_Client_MacOS_ARM64.tar.gz" ;;
        *) die "Unsupported platform: ${OS}/${ARCH}" ;;
    esac
    if [[ -z "${OUT_PATH}" ]]; then
        OUT_PATH="${XDG_DATA_HOME:-${HOME}/.local/share}/mewser/bin/${DEFAULT_BIN_NAME}"
    fi
fi

resolve_download_url() {
    local asset="$1"
    local json
    json="$(curl -fsSL "${API_URL}")"
    if command -v jq >/dev/null 2>&1; then
        printf '%s' "${json}" | jq -er --arg name "${asset}" '.assets[] | select(.name == $name) | .browser_download_url' | head -n1
    elif command -v python3 >/dev/null 2>&1; then
        printf '%s' "${json}" | python3 -c "
import json, sys
data = json.load(sys.stdin)
target = sys.argv[1]
for asset in data.get('assets', []):
    if asset.get('name') == target:
        print(asset['browser_download_url'])
        sys.exit(0)
sys.exit(1)
" "${asset}"
    elif command -v python >/dev/null 2>&1; then
        printf '%s' "${json}" | python -c "
import json, sys
data = json.load(sys.stdin)
target = sys.argv[1]
for asset in data.get('assets', []):
    if asset.get('name') == target:
        print(asset['browser_download_url'])
        sys.exit(0)
sys.exit(1)
" "${asset}"
    else
        die "jq, python3, or python is required to parse GitHub release metadata."
    fi
}

echo "==> Querying latest ${REPO} release for ${ASSET_NAME}..."
DOWNLOAD_URL="$(resolve_download_url "${ASSET_NAME}")" || die "Could not find asset '${ASSET_NAME}' in latest release."

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "${TMP_DIR}"' EXIT

ARCHIVE="${TMP_DIR}/${ASSET_NAME}"
echo "==> Downloading ${DOWNLOAD_URL}..."
curl -fL --progress-bar -o "${ARCHIVE}" "${DOWNLOAD_URL}"

EXTRACT_DIR="${TMP_DIR}/extract"
mkdir -p "${EXTRACT_DIR}"
case "${ASSET_NAME}" in
    *.tar.gz|*.tgz)
        command -v tar >/dev/null 2>&1 || die "tar is required."
        tar -xzf "${ARCHIVE}" -C "${EXTRACT_DIR}"
        ;;
    *.zip)
        command -v unzip >/dev/null 2>&1 || die "unzip is required."
        unzip -q "${ARCHIVE}" -d "${EXTRACT_DIR}"
        ;;
    *) die "Unsupported archive format: ${ASSET_NAME}" ;;
esac

BIN_PATH="$(find "${EXTRACT_DIR}" -type f \( -name 'masterdnsvpn-client*' -o -name 'MasterDnsVPN_Client*' -o -name 'masterdns*' \) ! -name '*.toml*' ! -name '*.txt' ! -name '*.md' | head -n1 || true)"
if [[ -z "${BIN_PATH}" ]]; then
    BIN_PATH="$(find "${EXTRACT_DIR}" -type f -executable | head -n1 || true)"
fi
[[ -n "${BIN_PATH}" ]] || die "Could not locate client binary inside archive."

mkdir -p "$(dirname "${OUT_PATH}")"
install -m 0755 "${BIN_PATH}" "${OUT_PATH}"
echo "==> Installed MasterDnsVPN client to ${OUT_PATH}"

if command -v file >/dev/null 2>&1; then
    file "${OUT_PATH}"
fi
if [[ "${IS_CROSS}" -eq 0 ]]; then
    "${OUT_PATH}" -version || "${OUT_PATH}" -help | head -n 5 || true
fi
