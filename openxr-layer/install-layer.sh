#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
LIB_DIR="${HOME}/.local/lib/psvr2-triggers"
MANIFEST_DIR="${XDG_DATA_HOME:-${HOME}/.local/share}/openxr/1/api_layers/implicit.d"
SO_PATH="${LIB_DIR}/libXrApiLayer_psvr2_triggers.so"
MANIFEST_PATH="${MANIFEST_DIR}/XrApiLayer_psvr2_triggers.json"

mkdir -p "${LIB_DIR}" "${MANIFEST_DIR}"

echo "[1/2] Compiling libXrApiLayer_psvr2_triggers.so..."
gcc -O2 -Wall -Wextra -shared -fPIC -fvisibility=hidden \
    "${SCRIPT_DIR}/psvr2_openxr_layer.c" \
    -o "${SO_PATH}" \
    -lpthread -lm

echo "[2/2] Writing OpenXR implicit API layer manifest..."
cat > "${MANIFEST_PATH}" <<EOF
{
    "file_format_version": "1.0.0",
    "api_layer": {
        "name": "XR_APILAYER_PSVR2_triggers",
        "library_path": "${SO_PATH}",
        "api_version": "1.0",
        "implementation_version": "1",
        "description": "Universal PSVR2 Sense Adaptive Triggers OpenXR API Layer",
        "disable_environment": "DISABLE_PSVR2_TRIGGERS_LAYER"
    }
}
EOF

echo "Installed successfully!"
echo "  Library : ${SO_PATH}"
echo "  Manifest: ${MANIFEST_PATH}"
echo "  Config  : ${HOME}/.config/psvr2-triggers/openxr-layer.conf (created on first VR launch)"
echo "  Log     : /tmp/psvr2-openxr-layer.log"
echo ""
echo "Tip: To disable for a single game, add DISABLE_PSVR2_TRIGGERS_LAYER=1 %command% in Steam Launch Options."
