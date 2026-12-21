#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR="${REPO_ROOT}/android/app/src/main/jniLibs"

cd "${REPO_ROOT}"
cargo ndk -t arm64-v8a -o "${OUT_DIR}" build --release --locked -p mewser-android-ffi

echo ""
echo "Built libmewser_android.so into ${OUT_DIR}/arm64-v8a/"
echo "Optional: place your arm64-v8a MasterDNS client binary at:"
echo "  ${OUT_DIR}/arm64-v8a/libmasterdns.so"
echo "MewserService automatically detects it via applicationInfo.nativeLibraryDir."
