# ClipRune

A native GPU-rendered Linux clipboard manager inspired by [Paste](https://pasteapp.io/), built with **Rust** and [`anomalyco/rune`](https://github.com/anomalyco/rune).

## Features

- **3 live-switchable layouts in Settings (`Ctrl+,` / `Ctrl+K`):**
  - **Bottom Strip (A)** — classic full-width Paste-style horizontal card carousel
  - **Spotlight (B)** — centered Raycast-style list with type filter chips + live preview pane
  - **Floating Dock (C)** — compact centered bottom dock + `Space` Quick Look preview drawer
- **Background daemon + instant Unix socket CLI** (`$XDG_RUNTIME_DIR/cliprune.sock`, mode `0600`)
- **Rich local history** (SQLite WAL under `~/.local/share/cliprune/`, dir `0700`, DB/images `0600`):
  - Text (preserves `text/html` on `Enter`, strips to plain text on `Shift+Enter`), Code, Link (domain badge), Color (live swatch), Image (`image/png`, max 5 MB), File URI
  - Source-app badge & search via GNOME Shell 50 bridge extension
  - Deduplication by SHA-256; ignores `x-kde-passwordManagerHint: secret`
- **Pinboards** (create, pin/unpin, protected from retention limits & Clear History)
- **Paste Stack** (FIFO queue, duplicate entries allowed, keyboard/button reorder, recording mode, headless `cliprune stack next`)
- **System Tray** icon & menu (`Toggle`, `Paste Stack`, `Pause Recording`, `Settings`, `Quit`)
- **GNOME Shell 50 Wayland bridge extension** (`gnome-extension/cliprune@cliprune.local`) with automatic `wl-paste --watch` fallback on wlroots compositors (Sway/Hyprland/etc.)

## Build & Install

```bash
cargo build --release
chmod +x scripts/install-gnome-ext.sh
./scripts/install-gnome-ext.sh
```

> On GNOME Wayland, log out and log back in once after first installing the extension, then run `gnome-extensions enable cliprune@cliprune.local`.

## Global Shortcut (No Portal Popup!)

In **Ubuntu Settings → Keyboard → Keyboard Shortcuts → Custom Shortcuts**:
- **Name:** `ClipRune`
- **Command:** `/home/lap60947/.gemini/antigravity/scratch/cliprune/target/release/cliprune toggle`
- **Shortcut:** `Super+Shift+V` (or any binding you like)

If the daemon isn't running yet, `cliprune toggle` starts it automatically in the background.

## CLI Commands

```bash
cliprune daemon [--show]   # Run background daemon
cliprune toggle            # Toggle panel (auto-starts daemon if needed)
cliprune show | hide       # Show / hide panel
cliprune stack             # Open directly on Paste Stack tab
cliprune stack toggle      # Toggle automatic Paste Stack recording
cliprune stack next        # Pop & copy next FIFO item headlessly
cliprune settings          # Open Settings modal
cliprune pause | resume    # Pause / resume clipboard recording
cliprune status            # Print JSON daemon status
cliprune quit              # Stop daemon cleanly
```

## Keyboard Shortcuts

| Key | Action |
| --- | --- |
| `←` / `→` (A, C) or `↑` / `↓` (B) | Move selection |
| `Enter` | Copy selected item (in `Stack`: pop FIFO `#1`) and hide |
| `Shift+Enter` | Copy plain text (in `Stack`: pop FIFO `#1` plain) and hide |
| `Alt+1..9` | Quick-copy slot 1–9 (in `Stack`: pop that slot) and hide |
| `Space` / `Ctrl+Space` | Toggle Quick Look preview |
| `Tab` / `Shift+Tab` | Cycle `History` → Pinboards → `Stack` |
| `/` or `Ctrl+F` | Focus search |
| `Ctrl+P` | Pin-to-Pinboard picker |
| `Ctrl+S` | Add selected item to Paste Stack |
| `Ctrl+Shift+S` | Toggle Paste Stack recording |
| `Shift+Arrows` | Reorder item in Paste Stack |
| `Delete` | Delete clip (`History`), unpin (`Pinboard`), or remove slot (`Stack`) |
| `Ctrl+,` or `Ctrl+K` | Open / close Settings |
| `Esc` | Unwind Pin picker → Settings → Quick Look → clear search → hide |

## Headless UI Snapshots & Tests

```bash
cargo test
cargo run -- --scene layout-a-dark --size 1280x305 --snap target/snaps/layout-a-dark.png
```
