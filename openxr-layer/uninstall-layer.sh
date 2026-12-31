#!/usr/bin/env bash
set -euo pipefail

LIB_PATH="${HOME}/.local/lib/psvr2-triggers/libXrApiLayer_psvr2_triggers.so"
MANIFEST_PATH="${XDG_DATA_HOME:-${HOME}/.local/share}/openxr/1/api_layers/implicit.d/XrApiLayer_psvr2_triggers.json"

rm -f "${MANIFEST_PATH}" "${LIB_PATH}"
echo "Removed PSVR2 Triggers OpenXR API Layer:"
echo "  - ${MANIFEST_PATH}"
echo "  - ${LIB_PATH}"
