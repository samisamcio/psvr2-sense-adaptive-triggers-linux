#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST_DIR="$ROOT_DIR/dist"
APPDIR="$DIST_DIR/PSVR2-Triggers.AppDir"
OUT_APPIMAGE="$DIST_DIR/PSVR2-Triggers-x86_64.AppImage"

echo "==> 1. Building Rust release binaries (psvr2-triggersd, psvr2-ctl, psvr2-memwatch, libpsvr2_triggers.so)..."
cd "$ROOT_DIR"
cargo build --release

echo "==> 2. Building native GTK3 + WebKit2GTK desktop GUI (psvr2-triggers-gui)..."
mkdir -p "$ROOT_DIR/target/release"
gcc -O2 -Wall -Wextra \
  "$ROOT_DIR/gui/main.c" \
  -o "$ROOT_DIR/target/release/psvr2-triggers-gui" \
  $(pkg-config --cflags --libs gtk+-3.0 webkit2gtk-4.1)

if [[ -f /usr/include/openxr/openxr.h ]]; then
  echo "==> 2b. Building universal OpenXR API Layer (libXrApiLayer_psvr2_triggers.so)..."
  gcc -O2 -Wall -Wextra -shared -fPIC -fvisibility=hidden \
    "$ROOT_DIR/openxr-layer/psvr2_openxr_layer.c" \
    -o "$ROOT_DIR/target/release/libXrApiLayer_psvr2_triggers.so" \
    -lpthread -lm
fi

echo "==> 3. Assembling AppDir at $APPDIR..."
rm -rf "$APPDIR"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/lib" "$APPDIR/usr/share/applications" "$APPDIR/usr/share/icons/hicolor/256x256/apps" "$APPDIR/usr/share/psvr2-triggers"

cp "$ROOT_DIR/target/release/psvr2-triggersd" "$APPDIR/usr/bin/"
cp "$ROOT_DIR/target/release/psvr2-triggers-gui" "$APPDIR/usr/bin/"
cp "$ROOT_DIR/target/release/psvr2-ctl" "$APPDIR/usr/bin/"
cp "$ROOT_DIR/target/release/psvr2-memwatch" "$APPDIR/usr/bin/"
cp "$ROOT_DIR/target/release/libpsvr2_triggers.so" "$APPDIR/usr/lib/"
if [[ -f "$ROOT_DIR/target/release/libXrApiLayer_psvr2_triggers.so" ]]; then
  cp "$ROOT_DIR/target/release/libXrApiLayer_psvr2_triggers.so" "$APPDIR/usr/lib/"
fi
cp -r "$ROOT_DIR/sdk" "$APPDIR/usr/share/psvr2-triggers/"
cp -r "$ROOT_DIR/plugins" "$APPDIR/usr/share/psvr2-triggers/"
cp "$ROOT_DIR/include/psvr2_triggers.h" "$APPDIR/usr/share/psvr2-triggers/"
cp "$ROOT_DIR/packaging/99-psvr2-sense.rules" "$APPDIR/usr/share/psvr2-triggers/"
if [[ -f "$ROOT_DIR/dist/SuperhotVR_PSVR2Triggers.dll" ]]; then
  mkdir -p "$APPDIR/usr/share/psvr2-triggers/mods"
  cp "$ROOT_DIR/dist/SuperhotVR_PSVR2Triggers.dll" "$APPDIR/usr/share/psvr2-triggers/mods/"
fi

cp "$ROOT_DIR/packaging/psvr2-triggers.desktop" "$APPDIR/psvr2-triggers.desktop"
cp "$ROOT_DIR/packaging/psvr2-triggers.desktop" "$APPDIR/usr/share/applications/psvr2-triggers.desktop"
cp "$ROOT_DIR/packaging/psvr2-triggers.svg" "$APPDIR/psvr2-triggers.svg"
if command -v rsvg-convert >/dev/null 2>&1; then
  rsvg-convert -w 256 -h 256 "$ROOT_DIR/packaging/psvr2-triggers.svg" -o "$APPDIR/psvr2-triggers.png"
  cp "$APPDIR/psvr2-triggers.png" "$APPDIR/usr/share/icons/hicolor/256x256/apps/psvr2-triggers.png"
  ln -sf psvr2-triggers.png "$APPDIR/.DirIcon"
fi

cat > "$APPDIR/AppRun" << 'EOF'
#!/usr/bin/env bash
HERE="$(dirname "$(readlink -f "${0}")")"
export PATH="$HERE/usr/bin:${PATH}"
export LD_LIBRARY_PATH="$HERE/usr/lib:${LD_LIBRARY_PATH:-}"

if [[ "${1:-}" == "--daemon" ]]; then
  shift
  exec "$HERE/usr/bin/psvr2-triggersd" "$@"
elif [[ "${1:-}" == "--ctl" ]]; then
  shift
  exec "$HERE/usr/bin/psvr2-ctl" "$@"
elif [[ "${1:-}" == "--memwatch" ]]; then
  shift
  exec "$HERE/usr/bin/psvr2-memwatch" "$@"
else
  exec "$HERE/usr/bin/psvr2-triggers-gui" "$@"
fi
EOF
chmod +x "$APPDIR/AppRun"

if command -v desktop-file-validate >/dev/null 2>&1; then
  desktop-file-validate "$APPDIR/psvr2-triggers.desktop"
fi

echo "==> 4. Packaging Type-2 AppImage..."
APPIMAGETOOL=""
if command -v appimagetool >/dev/null 2>&1; then
  APPIMAGETOOL="$(command -v appimagetool)"
elif [[ -x "$DIST_DIR/appimagetool-x86_64.AppImage" ]]; then
  APPIMAGETOOL="$DIST_DIR/appimagetool-x86_64.AppImage"
elif command -v curl >/dev/null 2>&1; then
  echo "Downloading official appimagetool-x86_64.AppImage..."
  if curl -fL "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage" \
       -o "$DIST_DIR/appimagetool-x86_64.AppImage"; then
    chmod +x "$DIST_DIR/appimagetool-x86_64.AppImage"
    APPIMAGETOOL="$DIST_DIR/appimagetool-x86_64.AppImage"
  fi
fi

if [[ -n "$APPIMAGETOOL" ]]; then
  TMP_WORK="/tmp/psvr2-appimage-build"
  rm -rf "$TMP_WORK"
  mkdir -p "$TMP_WORK"
  cp -a "$APPDIR" "$TMP_WORK/PSVR2-Triggers.AppDir"
  if [[ ! -f "$DIST_DIR/runtime-x86_64" ]] && command -v curl >/dev/null 2>&1; then
    echo "Downloading official Type-2 AppImage runtime-x86_64..."
    curl -fL "https://github.com/AppImage/type2-runtime/releases/download/continuous/runtime-x86_64" \
      -o "$DIST_DIR/runtime-x86_64" || true
  fi
  RUNTIME_FLAG=()
  if [[ -f "$DIST_DIR/runtime-x86_64" ]]; then
    cp "$DIST_DIR/runtime-x86_64" "$TMP_WORK/runtime-x86_64"
    RUNTIME_FLAG=(--runtime-file "$TMP_WORK/runtime-x86_64")
  fi
  if [[ "$APPIMAGETOOL" == *.AppImage ]]; then
    cp "$APPIMAGETOOL" "$TMP_WORK/appimagetool"
    chmod +x "$TMP_WORK/appimagetool"
    (cd "$TMP_WORK" && ./appimagetool --appimage-extract >/dev/null && OWD="$TMP_WORK" ARCH=x86_64 ./squashfs-root/AppRun ${RUNTIME_FLAG[@]+"${RUNTIME_FLAG[@]}"} ./PSVR2-Triggers.AppDir ./PSVR2-Triggers-x86_64.AppImage)
  else
    (cd "$TMP_WORK" && ARCH=x86_64 "$APPIMAGETOOL" ${RUNTIME_FLAG[@]+"${RUNTIME_FLAG[@]}"} ./PSVR2-Triggers.AppDir ./PSVR2-Triggers-x86_64.AppImage)
  fi
  cp "$TMP_WORK/PSVR2-Triggers-x86_64.AppImage" "$OUT_APPIMAGE.new"
  chmod +x "$OUT_APPIMAGE.new"
  mv -f "$OUT_APPIMAGE.new" "$OUT_APPIMAGE"
  rm -rf "$TMP_WORK"
  echo ""
  echo "SUCCESS! Built AppImage: $OUT_APPIMAGE"
  echo "  GUI mode   : $OUT_APPIMAGE"
  echo "  Daemon only: $OUT_APPIMAGE --daemon"
  echo "  CLI mode   : $OUT_APPIMAGE --ctl status"
else
  echo ""
  echo "AppDir is ready and runnable right now: $APPDIR/AppRun"
  echo "To pack into a single .AppImage file, install appimagetool (or run this script with internet access):"
  echo "  yay -S appimagetool-bin   # or curl appimagetool-x86_64.AppImage"
  echo "  ./packaging/build-appimage.sh"
fi
