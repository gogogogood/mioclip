#!/usr/bin/env bash
set -euo pipefail

VERSION=""
TARGET="x86_64-unknown-linux-gnu"
OUT_DIR="release"
SKIP_BUILD=0

while [ "$#" -gt 0 ]; do
  case "$1" in
    --version)
      VERSION="${2:?--version requires a value}"
      shift 2
      ;;
    --target)
      TARGET="${2:?--target requires a value}"
      shift 2
      ;;
    --out-dir)
      OUT_DIR="${2:?--out-dir requires a value}"
      shift 2
      ;;
    --skip-build)
      SKIP_BUILD=1
      shift
      ;;
    -h|--help)
      echo "Usage: $0 [--version <ver>] [--target <triple>] [--out-dir <dir>] [--skip-build]"
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 1
      ;;
  esac
done

case "$TARGET" in
  x86_64-unknown-linux-gnu)
    ARCH_LABEL="x86_64"
    FILE_ARCH="x86-64"
    ;;
  aarch64-unknown-linux-gnu)
    ARCH_LABEL="aarch64"
    FILE_ARCH="ARM aarch64"
    ;;
  *)
    echo "Unsupported Linux target: $TARGET" >&2
    exit 1
    ;;
esac

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
cd "$REPO_ROOT"

META_JSON="$(python3 - <<'PY'
import json, re
with open("nsh.json", "r", encoding="utf-8") as f:
    meta = json.load(f)
with open("Cargo.toml", "r", encoding="utf-8") as f:
    cargo_toml = f.read()
m = re.search(r'(?ms)\[workspace\.package\][^\[]*?version\s*=\s*"([^"]+)"', cargo_toml)
if not m:
    raise SystemExit("Could not parse [workspace.package].version from Cargo.toml")
cargo_ver = m.group(1)
if cargo_ver != meta["version"]:
    raise SystemExit(f"Version mismatch: Cargo.toml={cargo_ver} nsh.json={meta['version']}")
print(json.dumps({
    "name": meta["name"],
    "id": meta["id"],
    "version": meta["version"],
    "build": meta.get("build", 1),
    "icon": meta.get("icon", "icon.png"),
    "appearance": meta.get("appearance"),
    "singleInstance": bool(meta.get("singleInstance", False)),
    "updater": meta.get("updater") or {},
}))
PY
)"

APP_NAME="$(python3 -c 'import json,sys; print(json.loads(sys.argv[1])["name"])' "$META_JSON")"
META_VERSION="$(python3 -c 'import json,sys; print(json.loads(sys.argv[1])["version"])' "$META_JSON")"
ICON_PATH="$(python3 -c 'import json,sys; print(json.loads(sys.argv[1])["icon"])' "$META_JSON")"
VERSION="${VERSION:-$META_VERSION}"

if [ "$SKIP_BUILD" -eq 0 ]; then
  echo "Building pure-Rust $APP_NAME for $TARGET..."
  cargo build --release -p mioclip-app --bin MioClip --target "$TARGET"
fi

if [ -f "$REPO_ROOT/target/$TARGET/release/MioClip" ]; then
  BUILT_BIN="$REPO_ROOT/target/$TARGET/release/MioClip"
elif [ -f "$REPO_ROOT/target/release/MioClip" ]; then
  BUILT_BIN="$REPO_ROOT/target/release/MioClip"
else
  echo "Built binary not found for target $TARGET" >&2
  exit 1
fi

mkdir -p "$OUT_DIR"
OUT_ABS="$(cd "$OUT_DIR" && pwd)"
STAGE_DIR="$OUT_ABS/$APP_NAME"
rm -rf "$STAGE_DIR"
mkdir -p "$STAGE_DIR/nsh/assets"

cp "$BUILT_BIN" "$STAGE_DIR/$APP_NAME"
chmod 0755 "$STAGE_DIR/$APP_NAME"

if [ -f "$ICON_PATH" ]; then
  cp "$ICON_PATH" "$STAGE_DIR/nsh/icon.png"
fi

python3 - "$STAGE_DIR" "$VERSION" <<'PY'
import json, os, sys

stage_dir, version = sys.argv[1], sys.argv[2]
with open("nsh.json", "r", encoding="utf-8") as f:
    meta = json.load(f)

nsh_dir = os.path.join(stage_dir, "nsh")
app_json = {
    "name": meta["name"],
    "id": meta["id"],
    "version": version,
    "singleInstance": bool(meta.get("singleInstance", False)),
}
if meta.get("appearance"):
    app_json["appearance"] = meta["appearance"]

with open(os.path.join(nsh_dir, "app.json"), "w", encoding="utf-8") as f:
    json.dump(app_json, f, ensure_ascii=False, separators=(",", ":"))

updater = meta.get("updater") or {}
if updater.get("url") and updater.get("publicKey"):
    feed = {
        "id": meta["id"],
        "version": version,
        "name": meta["name"],
        "url": updater["url"],
        "source": updater.get("source", "runtime"),
        "publicKey": updater["publicKey"],
        "build": meta.get("build", 1),
    }
    with open(os.path.join(nsh_dir, "assets", "nsh-updater.json"), "w", encoding="utf-8") as f:
        json.dump(feed, f, ensure_ascii=False, separators=(",", ":"))
PY

cat > "$STAGE_DIR/README-LINUX.txt" <<'EOF'
MioClip Linux Portable Build (TEST)
===================================

Run:
  ./MioClip

Runtime requirements:
  - GTK 4.14+ (e.g. Ubuntu 24.04, Fedora 40+, Arch, Debian 13+)

Recommended optional tools:
  - Wayland clipboard: wl-clipboard (wl-copy / wl-paste)
  - Region screenshot:
      Wayland: grim + slurp (or spectacle / gnome-screenshot / flameshot)
      X11:     maim or scrot (or spectacle / gnome-screenshot / flameshot / imagemagick)
  - Offline OCR: tesseract-ocr (and tesseract-ocr-chi-sim for Chinese)
  - File picker: zenity or kdialog
  - Global text selection & middle-button tools bar: X11 session (XRecord/XFixes) or AT-SPI2
EOF

ARCH_INFO="$(file "$STAGE_DIR/$APP_NAME")"
echo "Built Linux binary: $ARCH_INFO"
if ! echo "$ARCH_INFO" | grep -q "$FILE_ARCH"; then
  echo "Expected $FILE_ARCH binary at $STAGE_DIR/$APP_NAME" >&2
  exit 1
fi

echo "--- Linked libraries (ldd) ---"
ldd "$STAGE_DIR/$APP_NAME" || true
echo "--- Highest required GLIBC symbol ---"
objdump -T "$STAGE_DIR/$APP_NAME" 2>/dev/null | grep -oE 'GLIBC_[0-9]+\.[0-9]+' | sort -Vu | tail -n 5 || true

TAR_PATH="$OUT_ABS/${APP_NAME}-${VERSION}-linux-${ARCH_LABEL}.tar.gz"
rm -f "$TAR_PATH"
tar -C "$OUT_ABS" -czf "$TAR_PATH" "$APP_NAME"
(
  cd "$OUT_ABS"
  sha256sum "${APP_NAME}-${VERSION}-linux-${ARCH_LABEL}.tar.gz" > SHA256SUMS.txt
)
echo "Created Linux portable tarball: $TAR_PATH"
ls -lh "$OUT_ABS"
