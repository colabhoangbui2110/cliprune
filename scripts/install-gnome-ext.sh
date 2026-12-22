#!/usr/bin/env bash
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
EXT_UUID="cliprune@cliprune.local"
SRC_DIR="$REPO_DIR/gnome-extension/$EXT_UUID"
DEST_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/gnome-shell/extensions/$EXT_UUID"
BIN_PATH="$REPO_DIR/target/release/cliprune"

mkdir -p "$(dirname "$DEST_DIR")"
ln -sfn "$SRC_DIR" "$DEST_DIR"

echo "Linked extension: $DEST_DIR -> $SRC_DIR"
if command -v gnome-extensions >/dev/null 2>&1; then
    if gnome-extensions info "$EXT_UUID" >/dev/null 2>&1; then
        gnome-extensions enable "$EXT_UUID" || true
        gnome-extensions info "$EXT_UUID"
    else
        echo ""
        echo "GNOME Shell has not discovered '$EXT_UUID' yet."
        echo "On Wayland, log out and log back in once, then run:"
        echo "  gnome-extensions enable $EXT_UUID"
    fi
fi

echo ""
echo "Global shortcut setup (GNOME Settings -> Keyboard -> Custom Shortcuts):"
echo "  Name:    ClipRune"
echo "  Command: $BIN_PATH toggle"
echo "  Key:     Super+Shift+V (or any shortcut you prefer)"
