#!/usr/bin/env bash
set -euo pipefail

if [[ $# -lt 2 ]]; then
    echo "Usage: $0 <version> <output-dir> [prev-release-tarball ...]" >&2
    exit 2
fi

VERSION="${1#v}"
OUT_DIR="$(mkdir -p "$2" && cd "$2" && pwd)"
shift 2

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN_PATH="$REPO_DIR/target/release/cliprune"
ARCH="linux-x86_64"
TAG="v${VERSION}"
PKG_NAME="cliprune-${TAG}-${ARCH}"
TARBALL_NAME="${PKG_NAME}.tar.gz"
MANIFEST_NAME="update-manifest.json"
EXT_SRC="$REPO_DIR/gnome-extension/cliprune@cliprune.local"

if [[ ! -x "$BIN_PATH" ]]; then
    echo "error: release binary not found at $BIN_PATH (run 'cargo build --release' first)" >&2
    exit 1
fi

TMP_ROOT="$(mktemp -d)"
trap 'rm -rf "$TMP_ROOT"' EXIT

STAGE="$TMP_ROOT/$PKG_NAME"
mkdir -p "$STAGE/scripts" "$STAGE/gnome-extension"
install -m 755 "$BIN_PATH" "$STAGE/cliprune"
cp "$REPO_DIR/README.md" "$REPO_DIR/README.en.md" "$STAGE/"
if [[ -f "$REPO_DIR/LICENSE" ]]; then
    cp "$REPO_DIR/LICENSE" "$STAGE/"
fi
install -m 755 "$REPO_DIR/scripts/install-gnome-ext.sh" "$STAGE/scripts/install-gnome-ext.sh"
cp -r "$EXT_SRC" "$STAGE/gnome-extension/"

rm -f "$OUT_DIR/$TARBALL_NAME" "$OUT_DIR/$MANIFEST_NAME" "$OUT_DIR/SHA256SUMS.txt" "$OUT_DIR"/cliprune-v*-to-"${TAG}"-"${ARCH}".patch

tar -czf "$OUT_DIR/$TARBALL_NAME" -C "$TMP_ROOT" "$PKG_NAME"

BIN_SHA="$(sha256sum "$BIN_PATH" | awk '{print $1}')"
BIN_SIZE="$(stat -c%s "$BIN_PATH")"
TAR_SHA="$(sha256sum "$OUT_DIR/$TARBALL_NAME" | awk '{print $1}')"
TAR_SIZE="$(stat -c%s "$OUT_DIR/$TARBALL_NAME")"
EXT_SHA="$("$BIN_PATH" ext-hash "$EXT_SRC")"

PATCH_RECORDS="$TMP_ROOT/patches.jsonl"
: > "$PATCH_RECORDS"

for PREV_TAR in "$@"; do
    if [[ ! -f "$PREV_TAR" ]]; then
        echo "error: previous tarball not found: $PREV_TAR" >&2
        exit 1
    fi
    BASE_NAME="$(basename "$PREV_TAR")"
    if [[ ! "$BASE_NAME" =~ ^cliprune-v([^[:space:]]+)-${ARCH}\.tar\.gz$ ]]; then
        echo "warning: skipping unrecognized tarball name: $BASE_NAME" >&2
        continue
    fi
    PREV_VER="${BASH_REMATCH[1]}"
    if [[ "$PREV_VER" == "$VERSION" ]]; then
        continue
    fi
    PREV_DIR="$TMP_ROOT/prev-${PREV_VER}"
    mkdir -p "$PREV_DIR"
    tar -xzf "$PREV_TAR" -C "$PREV_DIR" --no-same-owner
    PREV_BIN="$(find "$PREV_DIR" -maxdepth 2 -type f -name cliprune | head -n 1)"
    if [[ -z "$PREV_BIN" ]]; then
        echo "warning: no cliprune binary found inside $PREV_TAR" >&2
        continue
    fi
    FROM_SHA="$(sha256sum "$PREV_BIN" | awk '{print $1}')"
    PATCH_NAME="cliprune-v${PREV_VER}-to-${TAG}-${ARCH}.patch"
    PATCH_OUT="$OUT_DIR/$PATCH_NAME"
    read -r PATCH_SIZE PATCH_SHA < <("$BIN_PATH" patch-gen "$PREV_BIN" "$BIN_PATH" "$PATCH_OUT")
    python3 - "$PREV_VER" "$FROM_SHA" "$PATCH_NAME" "$PATCH_SHA" "$PATCH_SIZE" >> "$PATCH_RECORDS" <<'PY'
import json, sys
print(json.dumps({
    "from_version": sys.argv[1],
    "from_sha256": sys.argv[2],
    "asset": sys.argv[3],
    "sha256": sys.argv[4],
    "size": int(sys.argv[5]),
}))
PY
    echo "Generated patch: $PATCH_NAME (${PATCH_SIZE} bytes)"
done

python3 - "$VERSION" "$TAG" "$ARCH" "$BIN_SHA" "$BIN_SIZE" "$TARBALL_NAME" "$TAR_SHA" "$TAR_SIZE" "$EXT_SHA" "$PATCH_RECORDS" "$OUT_DIR/$MANIFEST_NAME" <<'PY'
import json, sys

version, tag, arch, bin_sha, bin_size, tar_name, tar_sha, tar_size, ext_sha, patch_path, out_path = sys.argv[1:]
patches = []
with open(patch_path, "r", encoding="utf-8") as fh:
    for line in fh:
        line = line.strip()
        if line:
            patches.append(json.loads(line))

manifest = {
    "schema": 1,
    "version": version,
    "tag": tag,
    "arch": arch,
    "binary_sha256": bin_sha,
    "binary_size": int(bin_size),
    "tarball": {
        "asset": tar_name,
        "sha256": tar_sha,
        "size": int(tar_size),
    },
    "extension": {
        "sha256": ext_sha,
    },
    "patches": patches,
}
with open(out_path, "w", encoding="utf-8") as fh:
    json.dump(manifest, fh, indent=2)
    fh.write("\n")
PY

(
    cd "$OUT_DIR"
    FILES=("$TARBALL_NAME")
    for p in cliprune-v*-to-"${TAG}"-"${ARCH}".patch; do
        [[ -f "$p" ]] && FILES+=("$p")
    done
    FILES+=("$MANIFEST_NAME")
    sha256sum "${FILES[@]}" > SHA256SUMS.txt
    sha256sum -c SHA256SUMS.txt
)
echo "Packaged release artifacts in $OUT_DIR"
