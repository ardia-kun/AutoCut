#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

VERSION="$(sed -n 's/^version=//p' module/module.prop | head -n 1)"
VERSION="${VERSION:-v1.0.0}"
TARGET="aarch64-unknown-linux-musl"
BIN_SRC="target/${TARGET}/release/autocut"
STAGE_DIR="$ROOT_DIR/target/pkg-stage"
DIST_DIR="$ROOT_DIR/dist"
ZIP_NAME="AutoCut-AdvanX1-${VERSION}.zip"
ZIP_PATH="$DIST_DIR/$ZIP_NAME"

echo "[1/5] Running host unit & integration tests..."
cargo test

echo "[2/5] Cross-compiling static ARM64 binary ($TARGET)..."
cargo build --release --target "$TARGET"

echo "[3/5] Verifying ARM64 static ELF binary..."
FILE_OUT="$(file "$BIN_SRC")"
echo "  $FILE_OUT"
case "$FILE_OUT" in
  *"ARM aarch64"*|*"AArch64"*) ;;
  *)
    echo "ERROR: Binary is not ARM aarch64!" >&2
    exit 1
    ;;
esac

if readelf -d "$BIN_SRC" 2>&1 | grep -q "NEEDED"; then
  echo "ERROR: Binary has dynamic library dependencies!" >&2
  readelf -d "$BIN_SRC" >&2
  exit 1
fi

echo "[4/5] Staging KernelSU module package..."
rm -rf "$STAGE_DIR"
mkdir -p "$STAGE_DIR" "$DIST_DIR"
cp -a module/. "$STAGE_DIR/"
mkdir -p "$STAGE_DIR/bin"
cp "$BIN_SRC" "$STAGE_DIR/bin/autocut"
chmod 0755 "$STAGE_DIR/bin/autocut" \
  "$STAGE_DIR/customize.sh" \
  "$STAGE_DIR/service.sh" \
  "$STAGE_DIR/action.sh" \
  "$STAGE_DIR/uninstall.sh" \
  "$STAGE_DIR/system/bin/autocut" \
  "$STAGE_DIR/META-INF/com/google/android/update-binary"

ln -sf autocut "$STAGE_DIR/bin/autocutd"
ln -sf autocut "$STAGE_DIR/bin/autocutctl"

echo "[5/5] Creating KernelSU flashable ZIP: $ZIP_PATH"
rm -f "$ZIP_PATH"
(
  cd "$STAGE_DIR"
  zip -ry9 "$ZIP_PATH" .
)

sha256sum "$ZIP_PATH"
ls -lh "$ZIP_PATH"
