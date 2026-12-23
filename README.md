# ClipRune

**🇻🇳 Tiếng Việt** | [🇬🇧 English](README.en.md)

Trình quản lý clipboard native cho Linux, render bằng GPU và lấy cảm hứng từ [Paste](https://pasteapp.io/), xây dựng bằng **Rust** và [`anomalyco/rune`](https://github.com/anomalyco/rune).

![ClipRune — Bottom Strip](docs/screenshots/bottom-strip-dark.png)

## Tính năng chính

- **3 bố cục chuyển trực tiếp trong Settings (`Ctrl+,` / `Ctrl+K`):**
  - **Bottom Strip:** dải thẻ ngang toàn chiều rộng màn hình kiểu Paste macOS.
  - **Spotlight:** danh sách giữa màn hình kèm khung xem trước trực tiếp.
  - **Floating Dock:** thanh dock gọn neo cố định ở 1 trong 4 cạnh (**Dưới / Trên / Trái / Phải** — tự đổi sang dạng sidebar dọc ở Trái/Phải) + xem trước nhanh bằng `Space`.
- **Tìm kiếm tiếng Việt không dấu & xếp hạng liên quan:** gõ `them` khớp `thêm`, `da nang` khớp `Đà Nẵng`, hỗ trợ nhiều từ khóa rời thứ tự xuyên nội dung và tên ứng dụng nguồn.
- **Bộ lọc nâng cao (`Ctrl+L`) & nút lọc nhanh `🔒 Secret`:** lọc theo loại nội dung (`Text`, `Code`, `Link`, `Color`, `Image`, `File`), trạng thái dữ liệu nhạy cảm (`Chỉ secret` / `Ẩn secret`), nguồn ứng dụng, nhãn Pinboard, mục đã ghim và thời gian copy (`24 giờ` / `7 ngày`).
- **Chọn nhiều thẻ & copy gộp (`Ctrl+M`):** đánh số thứ tự chọn, đổi dấu ngăn (`Xuống dòng`, `Dòng trống`, `Dấu phẩy`, `Khoảng trắng`) và gộp copy một lượt.
- **Tự động che dữ liệu nhạy cảm (Auto-mask):** nhận diện API key, JWT, token, private key, mật khẩu và thẻ thanh toán để che trên giao diện (bấm `🔒 Hiện` để xem tạm; copy vẫn lấy giá trị gốc) và bỏ qua clipboard có `x-kde-passwordManagerHint: secret`.
- **Lịch sử cục bộ bảo mật (SQLite WAL):** lưu tại `~/.local/share/cliprune/` (thư mục `0700`, DB và ảnh `0600`), tự khử trùng lặp theo SHA-256, gắn metadata ứng dụng nguồn (`Nguồn: <app>`), hỗ trợ rich text HTML (`Enter`) / plain text (`Shift+Enter`), ảnh PNG (tối đa 5 MB), màu sắc và danh sách file URI.
- **Pinboards & Paste Stack:** ghim mục quan trọng (không bị xóa khi dọn lịch sử) và xếp hàng dán tuần tự FIFO (có chế độ tự gom copy mới).
- **Daemon nền, System Tray & Tự khởi động cùng máy:** giao tiếp tức thì qua Unix socket `$XDG_RUNTIME_DIR/cliprune.sock` (`0600`), bật autostart bằng `cliprune autostart on` hoặc ngay trong Settings.

---

## Giao diện sản phẩm

### Spotlight — Danh sách + xem trước trực tiếp
![ClipRune — Spotlight](docs/screenshots/spotlight.png)

### Floating Dock + Quick Look (`Space`)
![ClipRune — Floating Dock với Quick Look](docs/screenshots/floating-dock-quicklook.png)

### Floating Dock dạng Sidebar dọc (Trái / Phải)
![ClipRune — Floating Dock Sidebar dọc](docs/screenshots/floating-dock-sidebar.png)

### Bộ lọc nâng cao (`Ctrl+L`) & Lọc Secret
![ClipRune — Bộ lọc nâng cao](docs/screenshots/filter-panel.png)

### Chọn nhiều thẻ & Copy gộp (`Ctrl+M`)
![ClipRune — Chọn nhiều thẻ và copy gộp](docs/screenshots/multi-select.png)

### Cài đặt — 3 bố cục, Dock 4 cạnh, Auto-mask & Autostart
![ClipRune — Settings](docs/screenshots/settings.png)

---

## Yêu cầu hệ thống (Linux)

- **Hệ điều hành:** Linux chạy **Wayland** với driver GPU hỗ trợ Vulkan/EGL.
- **Công cụ biên dịch:** `git`, trình biên dịch C (`gcc` / `build-essential` để biên dịch SQLite tích hợp), và **Rust toolchain** (Edition 2024, `rustc >= 1.85`).
- **Công cụ runtime:** `wl-clipboard` (`wl-copy` / `wl-paste`).
- **Môi trường desktop:**
  - **GNOME Wayland:** dùng extension cầu nối đi kèm trong `gnome-extension/cliprune@cliprune.local` (đã kiểm thử trên GNOME Shell 50).
  - **Sway / Hyprland / Niri (wlroots):** tự động chạy bằng `wl-paste --watch`, không cần cài extension.
- **Tùy chọn:** `ydotool` nếu muốn bật tính năng **Auto-paste** (tự động dán sau khi chọn thẻ).

---

## Hướng dẫn tải và cài đặt

### Cách nhanh: Tải bản build sẵn từ GitHub Releases

Tải `cliprune-v0.1.7-linux-x86_64.tar.gz` và `SHA256SUMS.txt` tại [GitHub Releases](https://github.com/colabhoangbui2110/cliprune/releases/latest):

```bash
sha256sum -c SHA256SUMS.txt
tar -xzf cliprune-v0.1.7-linux-x86_64.tar.gz
cd cliprune-v0.1.7-linux-x86_64
mkdir -p "$HOME/.local/bin"
install -m 755 cliprune "$HOME/.local/bin/cliprune"
./scripts/install-gnome-ext.sh   # Chỉ cần trên GNOME Wayland
```

> Bản build sẵn dành cho **Linux x86_64 (`glibc >= 2.43`, Ubuntu 26.04+)**. Nếu máy bạn dùng distro cũ hơn (`glibc < 2.43`), hãy build từ mã nguồn theo các bước bên dưới.

### Build từ mã nguồn

#### Bước 1: Cài gói phụ thuộc và Rust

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

**Cài Rust (nếu máy chưa có `cargo` / `rustc >= 1.85`):**
```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"
```

#### Bước 2: Tải mã nguồn và biên dịch

```bash
git clone https://github.com/colabhoangbui2110/cliprune.git
cd cliprune
cargo build --release
```

File thực thi sau khi build nằm tại `target/release/cliprune`.

### Bước 3: Cài `cliprune` vào `PATH`

```bash
mkdir -p "$HOME/.local/bin"
install -m 755 target/release/cliprune "$HOME/.local/bin/cliprune"
```

Đảm bảo `$HOME/.local/bin` đã có trong `PATH` (nếu chạy `which cliprune` chưa thấy, thêm `export PATH="$HOME/.local/bin:$PATH"` vào `~/.bashrc` hoặc `~/.zshrc` rồi mở lại terminal).

### Bước 4: Cài cầu nối clipboard theo desktop

#### Với GNOME Wayland (Ubuntu, Fedora Workstation...)

1. Kiểm tra phiên bản GNOME Shell hiện tại:
   ```bash
   gnome-shell --version
   ```
   > Mặc định [metadata.json](gnome-extension/cliprune@cliprune.local/metadata.json) khai báo `"shell-version": ["50"]`. Nếu máy bạn dùng bản GNOME khác (ví dụ 46, 47, 48, 49), hãy thêm số phiên bản chính đó vào mảng `"shell-version"` trước khi bật extension.

2. Cài và liên kết extension:
   ```bash
   chmod +x scripts/install-gnome-ext.sh
   ./scripts/install-gnome-ext.sh
   ```

3. Trên GNOME Wayland, **đăng xuất rồi đăng nhập lại một lần** sau lần cài đầu tiên để GNOME Shell nhận diện extension mới, sau đó chạy:
   ```bash
   gnome-extensions enable cliprune@cliprune.local
   ```

#### Với Sway / Hyprland / Niri (wlroots)

Bỏ qua bước extension GNOME. Chỉ cần đã cài `wl-clipboard` ở Bước 1, daemon ClipRune sẽ tự động phát hiện và theo dõi clipboard qua `wl-paste --watch`.

### Bước 5: Chạy daemon, bật tự khởi động và gán phím tắt toàn cục

1. Bật tự khởi động cùng máy (tạo file `~/.config/autostart/cliprune.desktop`) và khởi chạy daemon ngay:
   ```bash
   cliprune autostart on
   setsid -f cliprune daemon --show >/tmp/cliprune-daemon.log 2>&1
   ```

2. Kiểm tra trạng thái hoạt động:
   ```bash
   cliprune status
   ```
   Kết quả mong đợi trên GNOME Wayland:
   ```json
   {"data_control":false,"extension_connected":true,"running":true,"visible":true}
   ```
   *(Trên wlroots/Hyprland/Sway, `"data_control":true` sẽ được bật thay cho `"extension_connected"`.)*

3. Gán phím tắt mở nhanh ClipRune:
   - Vào **Settings → Keyboard → Keyboard Shortcuts → Custom Shortcuts** (trên GNOME) và thêm phím tắt mới:
     - **Name:** `ClipRune`
     - **Command:** `/home/<ten-user>/.local/bin/cliprune toggle` (hoặc `cliprune toggle` nếu `~/.local/bin` có trong session `PATH`)
     - **Shortcut:** gợi ý **`Ctrl+Alt+V`**, **`Alt+V`** hoặc **`Super+Shift+V`**
   - *Lưu ý:*
     - Nếu daemon chưa chạy, lệnh `cliprune toggle` sẽ tự động khởi chạy daemon ở chế độ nền.
     - Không nên đặt phím mở là `Ctrl+V` nếu bạn định bật Auto-paste (`ydotool`) vì sẽ xung đột với phím dán hệ thống.
     - Khi bật bộ gõ tiếng Việt (Unikey/IBus), tổ hợp `Ctrl+Alt+V` hoặc `Alt+V` thường ổn định hơn `Super+Shift+V` trong một số ứng dụng Electron.

### Bước 6 (Tùy chọn): Tự động dán thẳng vào con trỏ (Auto-paste)

- **Trên GNOME Wayland:** ClipRune hỗ trợ **tự động dán gốc ngay qua extension đi kèm** (`Clutter.VirtualInputDevice`) — không cần cài `ydotool` hay cấp quyền `sudo`. Chỉ cần đăng xuất/đăng nhập lại một lần sau khi cài hoặc cập nhật extension, rồi mở **Settings (`Ctrl+,`) → Auto-paste → `Tự động dán (GNOME)`**. Extension tự gửi **`Ctrl+Shift+V`** cho terminal (GNOME Terminal, Ptyxis, Alacritty, Kitty, Konsole, WezTerm, Foot, Ghostty...) và **`Ctrl+V`** cho ứng dụng thường (vì vậy nên đặt phím mở nhanh là `Alt+V` hoặc `Ctrl+Alt+V` để không trùng).
- **Trên Sway / Hyprland / Niri (wlroots):** dùng `ydotool` làm fallback theo các bước bên dưới:

1. Cài `ydotool` (đã gồm dịch vụ `ydotoold`):
   ```bash
   # Ubuntu / Debian
   sudo apt update && sudo apt install -y ydotool
   # Fedora: sudo dnf install -y ydotool
   # Arch:   sudo pacman -S ydotool
   ```

2. Cấp quyền thiết bị `/dev/uinput` cho user hiện tại:
   ```bash
   echo 'KERNEL=="uinput", GROUP="input", MODE="0660", OPTIONS+="static_node=uinput"' | sudo tee /etc/udev/rules.d/80-uinput.rules
   sudo usermod -aG input "$USER"
   sudo udevadm control --reload-rules && sudo udevadm trigger
   ```

3. **Đăng xuất rồi đăng nhập lại** để phiên làm việc nhận nhóm `input` và tự chạy `ydotool.service`. Kiểm tra lại bằng:
   ```bash
   systemctl --user status ydotool
   ```

4. Khởi động lại daemon ClipRune (`cliprune quit && setsid -f cliprune daemon >/tmp/cliprune-daemon.log 2>&1`), mở **Settings (`Ctrl+,`) → Auto-paste → `Tự động dán (ydotool)`**.

> Lưu ý: Fallback `ydotool` hiện gửi tổ hợp `Ctrl+V` (trên terminal dùng `Ctrl+Shift+V` vẫn cần dán thủ công).

---

## Lệnh CLI

```bash
cliprune daemon [--show]           # Chạy daemon nền (thêm --show để mở ngay giao diện)
cliprune toggle                    # Bật/tắt bảng ClipRune (tự khởi chạy daemon nếu chưa chạy)
cliprune show | hide               # Hiện / ẩn bảng ClipRune
cliprune stack                     # Mở thẳng tab Paste Stack
cliprune stack toggle              # Bật / tắt chế độ tự gom copy vào Paste Stack
cliprune stack next                # Lấy và copy mục đầu tiên (#1 FIFO) trong Stack không cần mở UI
cliprune settings                  # Mở cửa sổ Settings
cliprune pause | resume            # Tạm dừng / tiếp tục ghi clipboard
cliprune autostart [on|off|status] # Bật / tắt / xem trạng thái tự khởi động cùng máy
cliprune update [--check]          # Kiểm tra hoặc cập nhật bản mới (tự dùng delta .patch khi phù hợp)
cliprune version                   # In phiên bản hiện tại
cliprune status                    # In trạng thái daemon dạng JSON
cliprune quit                      # Dừng daemon sạch sẽ
```

---

## Phím tắt trong ứng dụng

| Phím tắt | Chức năng |
| --- | --- |
| `←` / `→` (Bottom Strip, Dock ngang) hoặc `↑` / `↓` (Spotlight, Dock dọc) | Di chuyển chọn thẻ |
| `Home` / `End` / `PageUp` / `PageDown` | Nhảy đầu/cuối danh sách hoặc cuộn nhanh ±5 thẻ (khi không focus ô tìm kiếm) |
| `Enter` | Copy mục đang chọn (trong `Stack`: lấy mục `#1` FIFO; khi đang chọn nhiều thẻ: copy gộp; trong ô tìm kiếm / modal: xác nhận nhanh) |
| `Shift+Enter` | Copy dạng văn bản thuần (Plain text) và ẩn bảng |
| `Alt+1..9` | Copy nhanh vị trí 1–9 và ẩn bảng |
| `Space` / `Ctrl+Space` | Bật / tắt khung xem trước Quick Look |
| `Tab` / `Shift+Tab` | Chuyển lần lượt giữa `History` → các Pinboard → `Stack` |
| `Ctrl+1..9` | Nhảy thẳng tab (`Ctrl+1` History, `Ctrl+2..8` Pinboard, `Ctrl+9` Stack) |
| `Ctrl+F` | Bật/tắt focus ô tìm kiếm 2 chiều (giữ nguyên từ khóa đang lọc); `/` chỉ focus tìm kiếm; gõ ký tự bất kỳ để tự tìm (Type-to-search); `↓` trong Bottom Strip / Dock ngang để thoát ô tìm kiếm |
| `Ctrl+H` | Bật / tắt đánh dấu Secret cho thẻ đang chọn |
| `Ctrl+Shift+L` | Bật / tắt lọc nhanh chỉ hiện mục Secret |
| `Ctrl+Shift+P` | Tạm dừng / tiếp tục ghi clipboard |
| `Ctrl+L` | Mở / đóng hộp thoại Bộ lọc nâng cao |
| `Ctrl+M` | Chọn / bỏ chọn thẻ hiện tại để copy gộp nhiều thẻ |
| `Ctrl+P` | Mở hộp thoại ghim / quản lý Pinboard |
| `Ctrl+S` | Đưa thẻ đang chọn vào Paste Stack |
| `Ctrl+Shift+S` | Bật / tắt tự gom mục copy mới vào Paste Stack |
| `Shift+Phím mũi tên` | Đổi thứ tự thẻ trong Paste Stack |
| `Delete` | Xóa clip (`History`), bỏ ghim (`Pinboard`), hoặc gỡ khỏi `Stack` (bị chặn khi đang focus ô tìm kiếm) |
| `Ctrl+,` hoặc `Ctrl+K` | Mở / đóng Settings |
| `Esc` | Đóng lần lượt: Pin picker → Settings → Bộ lọc → Quick Look → Bỏ chọn nhiều thẻ → Xóa từ khóa tìm kiếm → Bỏ focus ô tìm kiếm rỗng → Ẩn bảng |

---

## Vị trí dữ liệu & Gỡ cài đặt

- **CSDL lịch sử & ảnh:** `~/.local/share/cliprune/` (`cliprune.db`, `images/`)
- **File autostart:** `~/.config/autostart/cliprune.desktop`
- **Extension GNOME:** `~/.local/share/gnome-shell/extensions/cliprune@cliprune.local`
- **Unix socket & ảnh tạm:** `$XDG_RUNTIME_DIR/cliprune.sock`, `$XDG_RUNTIME_DIR/cliprune/`

Để gỡ sạch ClipRune:
```bash
cliprune quit || true
cliprune autostart off || true
gnome-extensions disable cliprune@cliprune.local 2>/dev/null || true
rm -rf ~/.local/share/gnome-shell/extensions/cliprune@cliprune.local
rm -f ~/.local/bin/cliprune
# Xóa thêm dữ liệu lịch sử nếu muốn:
# rm -rf ~/.local/share/cliprune
```

---

## Phát triển, kiểm thử & chụp ảnh UI headless

```bash
# Chạy toàn bộ test (unit + store + state + UI)
cargo test

# Chụp ảnh giao diện headless (chỉ hỗ trợ ở bản debug)
cargo run -- --scene layout-a-dark --size 1280x368 --snap target/snaps/layout-a-dark.png
cargo run -- --scene filter-panel --size 1280x620 --snap target/snaps/filter-panel.png
```
