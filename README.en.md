# ClipRune

[🇻🇳 Tiếng Việt](README.md) | **🇬🇧 English**

A native GPU-rendered clipboard manager for Linux inspired by [Paste](https://pasteapp.io/), built with **Rust** and [`anomalyco/rune`](https://github.com/anomalyco/rune).

![ClipRune — Bottom Strip](docs/screenshots/bottom-strip-dark.png)

## Key Features

- **3 live-switchable layouts in Settings (`Ctrl+,` / `Ctrl+K`):**
  - **Bottom Strip:** full-width macOS Paste-style horizontal card carousel.
  - **Spotlight:** centered list view with live side-by-side preview pane.
  - **Floating Dock:** compact dock anchored to any of 4 screen edges (**Bottom / Top / Left / Right** — automatically switches to a vertical sidebar on Left/Right) + `Space` Quick Look drawer.
- **Accent-insensitive Vietnamese & ranked multi-token search:** typing `them` matches `thêm`, `da nang` matches `Đà Nẵng`, and out-of-order tokens search across both content and source app metadata.
- **Advanced Filters (`Ctrl+L`) & quick `🔒 Secret` chip:** filter by content type (`Text`, `Code`, `Link`, `Color`, `Image`, `File`), sensitivity (`Secret only` / `Hide secrets`), source app, Pinboard tag, pinned status, and copy time (`24h` / `7d`).
- **Multi-select & Merge Copy (`Ctrl+M`):** select multiple cards in order, cycle separator (`Newline`, `Blank line`, `Comma`, `Space`), and copy merged text in one step.
- **Auto-masking for sensitive data:** detects API keys, JWTs, tokens, private keys, passwords, and payment cards and masks them in the UI (click `🔒 Hiện` to temporarily reveal; copying always copies the real value), while skipping clipboard items marked `x-kde-passwordManagerHint: secret`.
- **Secure local history (SQLite WAL):** stored under `~/.local/share/cliprune/` (dir `0700`, DB and images `0600`), SHA-256 deduplicated, tagged with source app metadata, with rich HTML (`Enter`) / plain text (`Shift+Enter`), PNG images (up to 5 MB), live color swatches, and file URI lists.
- **Pinboards & Paste Stack:** pin important items (protected from retention limits and Clear History) and queue items in a FIFO Paste Stack with optional auto-recording.
- **Background daemon, System Tray & Autostart:** instant IPC over Unix socket `$XDG_RUNTIME_DIR/cliprune.sock` (`0600`), enable login autostart via `cliprune autostart on` or in Settings.
- **Native auto-paste to cursor:** on GNOME Wayland, the bundled extension pastes directly via `Clutter.VirtualInputDevice` (automatically sends `Ctrl+Shift+V` in terminals and `Ctrl+V` in regular apps); on wlroots compositors, falls back to `ydotool`.

---

## Screenshots

### Spotlight — List + live preview
![ClipRune — Spotlight](docs/screenshots/spotlight.png)

### Floating Dock + Quick Look (`Space`)
![ClipRune — Floating Dock with Quick Look](docs/screenshots/floating-dock-quicklook.png)

### Floating Dock Vertical Sidebar (Left / Right)
![ClipRune — Floating Dock Vertical Sidebar](docs/screenshots/floating-dock-sidebar.png)

### Advanced Filters (`Ctrl+L`) & Secret Filter
![ClipRune — Advanced Filters](docs/screenshots/filter-panel.png)

### Multi-select & Merge Copy (`Ctrl+M`)
![ClipRune — Multi-select and merge copy](docs/screenshots/multi-select.png)

### Settings — 3 layouts, 4-edge Dock, Shortcut, Auto-mask & Autostart
![ClipRune — Settings](docs/screenshots/settings.png)

---

## System Requirements (Linux)

- **OS:** Linux running **Wayland** with Vulkan/EGL GPU drivers.
- **Build tools (when building from source):** `git`, a C compiler (`gcc` / `build-essential` for bundled SQLite), and the **Rust toolchain** (Edition 2024, `rustc >= 1.85`).
- **Runtime dependency:** `wl-clipboard` (`wl-copy` / `wl-paste`).
- **Desktop environment:**
  - **GNOME Wayland:** uses the bundled bridge extension in `gnome-extension/cliprune@cliprune.local` (tested on GNOME Shell 50).
  - **Sway / Hyprland / Niri (wlroots):** automatically falls back to `wl-paste --watch`; no extension needed.
- **Optional:** `ydotool` for auto-paste on wlroots compositors (not needed on GNOME Wayland).

---

## Download & Installation

### Quick Install: Prebuilt GitHub Release

Download `cliprune-v0.1.7-linux-x86_64.tar.gz` and `SHA256SUMS.txt` from [GitHub Releases](https://github.com/colabhoangbui2110/cliprune/releases/latest):

```bash
sha256sum -c SHA256SUMS.txt
tar -xzf cliprune-v0.1.7-linux-x86_64.tar.gz
cd cliprune-v0.1.7-linux-x86_64
mkdir -p "$HOME/.local/bin"
install -m 755 cliprune "$HOME/.local/bin/cliprune"
./scripts/install-gnome-ext.sh   # GNOME Wayland only
```

> The prebuilt binary targets **Linux x86_64 (`glibc >= 2.43`, Ubuntu 26.04+)**. If you are on an older distribution (`glibc < 2.43`), build from source using the steps below.

### Build from Source

#### Step 1: Install Dependencies & Rust

**Ubuntu / Debian:**
```bash
sudo apt update
sudo apt install -y git curl build-essential wl-clipboard
```

**Fedora:**
```bash
sudo dnf install -y git curl gcc wl-clipboard
```

**Arch Linux:**
```bash
sudo pacman -S --needed git curl base-devel wl-clipboard
```

**Install Rust (if `cargo` / `rustc >= 1.85` is not installed yet):**
```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"
```

#### Step 2: Clone & Build

```bash
git clone https://github.com/colabhoangbui2110/cliprune.git
cd cliprune
cargo build --release
```

The compiled binary is written to `target/release/cliprune`.

### Step 3: Install `cliprune` into `PATH`

```bash
mkdir -p "$HOME/.local/bin"
install -m 755 target/release/cliprune "$HOME/.local/bin/cliprune"
```

Make sure `$HOME/.local/bin` is in your `PATH` (if `which cliprune` returns nothing, add `export PATH="$HOME/.local/bin:$PATH"` to `~/.bashrc` or `~/.zshrc` and restart your shell).

### Step 4: Set Up the Clipboard Bridge

#### On GNOME Wayland (Ubuntu, Fedora Workstation, etc.)

1. Check your GNOME Shell version:
   ```bash
   gnome-shell --version
   ```
   > [metadata.json](gnome-extension/cliprune@cliprune.local/metadata.json) declares `"shell-version": ["50"]` by default. If you run a different major version (e.g. 46, 47, 48, 49), add it to the `"shell-version"` array before enabling the extension.

2. Link and enable the extension:
   ```bash
   chmod +x scripts/install-gnome-ext.sh
   ./scripts/install-gnome-ext.sh
   ```

3. On GNOME Wayland, **log out and log back in once** after the initial install so GNOME Shell discovers the extension, then run:
   ```bash
   gnome-extensions enable cliprune@cliprune.local
   ```

#### On Sway / Hyprland / Niri (wlroots)

Skip the GNOME extension step. As long as `wl-clipboard` is installed (Step 1), the ClipRune daemon automatically monitors clipboard updates via `wl-paste --watch`.

### Step 5: Start the Daemon, Enable Autostart & Set Global Shortcut

1. Enable autostart (creates `~/.config/autostart/cliprune.desktop`) and launch the daemon now:
   ```bash
   cliprune autostart on
   setsid -f cliprune daemon --show >/tmp/cliprune-daemon.log 2>&1
   ```

2. Verify status:
   ```bash
   cliprune status
   ```
   Expected output on GNOME Wayland:
   ```json
   {"data_control":false,"extension_can_paste":true,"extension_connected":true,"running":true,"visible":true,"ydotool_socket":false}
   ```
   *(On wlroots compositors, `"data_control":true` is reported instead of `"extension_connected"`.)*

3. Configure your global toggle shortcut:
   - On GNOME, open ClipRune **Settings (`Ctrl+,`) → Global Shortcut** to pick a preset (`Alt+V`, `Ctrl+Alt+V`, `Ctrl+Shift+V`, `Super+Shift+V`) or enter a custom binding directly.
   - Alternatively, configure it manually in **GNOME Settings → Keyboard → Keyboard Shortcuts → Custom Shortcuts**:
     - **Name:** `ClipRune`
     - **Command:** `/home/<your-user>/.local/bin/cliprune toggle` (or `cliprune toggle` if `~/.local/bin` is in your session `PATH`)
     - **Shortcut:** **`Alt+V`** or **`Ctrl+Alt+V`** recommended
   - *Tips:*
     - `cliprune toggle` automatically launches the daemon in the background if it is not running yet.
     - Avoid `Ctrl+V` (collides with standard paste) and `Ctrl+Shift+V` (collides with terminal auto-paste).
     - When using Vietnamese input methods (Unikey/IBus), `Alt+V` and `Ctrl+Alt+V` are generally more reliable than `Super+Shift+V` inside Electron apps.

### Step 6 (Optional): Auto-paste Straight to Cursor

- **On GNOME Wayland:** ClipRune supports **native auto-paste directly through its bundled extension** (`Clutter.VirtualInputDevice`) — no `ydotool` or `sudo` needed. Log out and back in once after installing or updating the extension, then open **Settings (`Ctrl+,`) → Auto-paste → `Tự động dán (GNOME)`**. The extension automatically sends **`Ctrl+Shift+V`** in terminals (GNOME Terminal, Ptyxis, Alacritty, Kitty, Konsole, WezTerm, Foot, Ghostty, etc.) and **`Ctrl+V`** in regular apps.
- **On Sway / Hyprland / Niri (wlroots):** install `ydotool` as a fallback:

1. Install `ydotool` (includes `ydotoold`):
   ```bash
   # Ubuntu / Debian
   sudo apt update && sudo apt install -y ydotool
   # Fedora: sudo dnf install -y ydotool
   # Arch:   sudo pacman -S ydotool
   ```

2. Grant `/dev/uinput` access to your user:
   ```bash
   echo 'KERNEL=="uinput", GROUP="input", MODE="0660", OPTIONS+="static_node=uinput"' | sudo tee /etc/udev/rules.d/80-uinput.rules
   sudo usermod -aG input "$USER"
   sudo udevadm control --reload-rules && sudo udevadm trigger
   ```

3. **Log out and log back in** so your session picks up the `input` group and starts `ydotool.service`. Verify with:
   ```bash
   systemctl --user status ydotool
   ```

4. Restart the ClipRune daemon (`cliprune quit && setsid -f cliprune daemon >/tmp/cliprune-daemon.log 2>&1`), then enable **Settings (`Ctrl+,`) → Auto-paste → `Tự động dán (ydotool)`**.

> Note: the `ydotool` fallback currently sends `Ctrl+V` (terminals using `Ctrl+Shift+V` still require manual paste).

---

## CLI Commands

```bash
cliprune daemon [--show]           # Run background daemon (add --show to open UI immediately)
cliprune toggle                    # Toggle ClipRune panel (auto-starts daemon if needed)
cliprune show | hide               # Show / hide panel
cliprune stack                     # Open directly on Paste Stack tab
cliprune stack toggle              # Toggle automatic Paste Stack recording
cliprune stack next                # Pop & copy next FIFO item (#1) without opening the UI
cliprune settings                  # Open Settings modal
cliprune pause | resume            # Pause / resume clipboard recording
cliprune autostart [on|off|status] # Enable / disable / inspect login autostart
cliprune update [--check]          # Check or apply updates (uses delta .patch when applicable)
cliprune version                   # Print current version
cliprune status                    # Print JSON daemon status
cliprune quit                      # Stop daemon cleanly
```

---

## Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| `←` / `→` (Bottom Strip, horizontal Dock) or `↑` / `↓` (Spotlight, vertical Dock) | Move selection |
| `Home` / `End` / `PageUp` / `PageDown` | Jump to start/end or scroll ±5 items (when search is not focused) |
| `Enter` | Copy selected item (in `Stack`: pop FIFO `#1`; with multi-select: merge copy; inside search or modal inputs: quick confirm/submit) |
| `Shift+Enter` | Copy as plain text and hide |
| `Alt+1..9` | Quick-copy slot 1–9 and hide |
| `Space` / `Ctrl+Space` | Toggle Quick Look preview |
| `Tab` / `Shift+Tab` | Cycle `History` → Pinboards → `Stack` |
| `Ctrl+1..9` | Jump directly to tab (`Ctrl+1` History, `Ctrl+2..8` Pinboards, `Ctrl+9` Stack) |
| `Ctrl+F` | Two-way toggle search focus (keeps current query); `/` focuses search only; type any printable key for Type-to-search; `↓` exits search in Bottom Strip / horizontal Dock |
| `Ctrl+H` | Toggle Secret flag on the selected card |
| `Ctrl+Shift+L` | Toggle quick `Secret only` filter |
| `Ctrl+Shift+P` | Pause / resume clipboard recording |
| `Ctrl+L` | Open / close Advanced Filters modal |
| `Ctrl+M` | Toggle selected card in multi-select merge mode |
| `Ctrl+P` | Open Pin-to-Pinboard picker / manager |
| `Ctrl+S` | Push selected item to Paste Stack |
| `Ctrl+Shift+S` | Toggle automatic Paste Stack recording |
| `Shift+Arrows` | Reorder item in Paste Stack |
| `Delete` | Delete clip (`History`), unpin (`Pinboard`), or remove slot (`Stack`) (guarded while search is focused) |
| `Ctrl+,` or `Ctrl+K` | Open / close Settings |
| `Esc` | Unwind: Pin picker → Settings → Filters → Quick Look → Clear multi-select → Clear search → Unfocus empty search → Hide |

---

## Data Locations & Uninstall

- **History database & images:** `~/.local/share/cliprune/` (`cliprune.db`, `images/`)
- **Autostart entry:** `~/.config/autostart/cliprune.desktop`
- **GNOME extension:** `~/.local/share/gnome-shell/extensions/cliprune@cliprune.local`
- **Unix socket & temp images:** `$XDG_RUNTIME_DIR/cliprune.sock`, `$XDG_RUNTIME_DIR/cliprune/`

To uninstall cleanly:
```bash
cliprune quit || true
cliprune autostart off || true
gnome-extensions disable cliprune@cliprune.local 2>/dev/null || true
rm -rf ~/.local/share/gnome-shell/extensions/cliprune@cliprune.local
rm -f ~/.local/bin/cliprune
# Optionally delete saved clipboard history:
# rm -rf ~/.local/share/cliprune
```

---

## Development, Tests & Headless UI Snapshots

```bash
# Run all tests (unit + store + state + UI)
cargo test

# Render headless UI snapshots (supported in debug builds only)
cargo run -- --scene layout-a-dark --size 1280x368 --snap target/snaps/layout-a-dark.png
cargo run -- --scene filter-panel --size 1280x620 --snap target/snaps/filter-panel.png
```
