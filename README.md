# hukiime

A standalone Taiwanese IME (Input Method Engine) for Linux Wayland and Android, written in Rust.
Supports any `.cin`-format input method table — Dayi, Cangjie, Simplex, and more.

No fcitx5 or iBus required.

<!-- GIF: typing demo — candidate window, selection, commit -->
<!-- ![demo](docs/demo.gif) -->

---

## Features

- **Linux Wayland** — native `zwp_input_method_v2` adapter; works in foot, terminator, Firefox, and any app that supports `zwp_text_input_v3`
- **GTK3 module** — `im-hukiime.so` for apps that don't support the Wayland input method protocol
- **Qt6 module** — `libhukiime-qt-immodule.so`
- **Android** — self-contained `InputMethodService`; no daemon needed
- **Multi-engine** — load multiple `.cin` tables, cycle with Ctrl+Shift (Linux) or from the tray
- **System tray** — SNI/D-Bus icon shows current mode (中 / EN); left-click toggles, right-click cycles engines
- **Paginated candidates** — up to 10 per page, PgUp/PgDn to navigate
- **Configurable switching** — Shift tap, Ctrl+Space, or framework-driven

---

## Requirements

### Linux

- Rust (stable, 1.70+)
- Wayland compositor with `zwp_input_method_v2` support (e.g. Hyprland, sway)
- For GTK3 module: `libgtk-3-dev`, `libcairo2-dev`
- For Qt6 module: Qt6 dev packages, `cmake`
- For system tray: a tray host that supports the StatusNotifierItem spec (e.g. waybar)

### Android

- Android SDK, NDK r28+, API 34
- Rust with `aarch64-linux-android` target (`cargo-ndk`)
- JDK 21

---

## Installation

### Linux — daemon + Wayland adapter

```bash
cargo build --release -p hukiime-cli -p hukiime-tray

# Install binaries
install -Dm755 target/release/hukiimed     ~/.local/bin/hukiimed
install -Dm755 target/release/hukiime-wayland ~/.local/bin/hukiime-wayland
install -Dm755 target/release/hukiime-ctl  ~/.local/bin/hukiime-ctl
install -Dm755 target/release/hukiime-tray ~/.local/bin/hukiime-tray
```

Add a `.cin` file as your first engine:

```bash
hukiime-ctl add /path/to/dayi3.cin
# or with an optional config:
hukiime-ctl add /path/to/dayi3.cin /path/to/dayi3.toml
# or via GUI file picker:
hukiime-ctl add --portal
```

Start the services:

```bash
systemctl --user start hukiimed hukiime-wayland hukiime-tray
# Auto-start on login:
systemctl --user enable hukiimed hukiime-wayland hukiime-tray
```

### Linux — GTK3 module

```bash
cd crates/gtk-immodule
make
sudo install -m 755 im-hukiime.so \
    /usr/lib/x86_64-linux-gnu/gtk-3.0/3.0.0/immodules/
sudo /usr/lib/x86_64-linux-gnu/libgtk-3-0/gtk-query-immodules-3.0 --update-cache
```

Set the environment variable for GTK3 apps that don't use the Wayland IM protocol:

```bash
export GTK_IM_MODULE=hukiime
```

### Linux — Qt6 module

```bash
cd crates/qt-immodule
cmake -B build -DCMAKE_BUILD_TYPE=Release
cmake --build build
sudo install -m 755 build/libhukiime-qt-immodule.so \
    /usr/lib/x86_64-linux-gnu/qt6/plugins/platforminputcontexts/
```

```bash
QT_IM_MODULE=hukiime <your-qt-app>
```

### Android

Build the Rust JNI library:

```bash
cargo ndk -t arm64-v8a build --release -p hukiime-android
cp target/aarch64-linux-android/release/libhukiime_android.so \
   android/app/src/main/jniLibs/arm64-v8a/
```

Build the APK:

```bash
cd android
export JAVA_HOME=/usr/lib/jvm/java-21-openjdk-amd64
./gradlew assembleDebug
```

Install on device:

```bash
adb install app/build/outputs/apk/debug/app-debug.apk
```

After enabling hukiime as the active IME, open the **Setup** screen to import your `.cin` (and optionally `.toml`) file.

---

## Configuration

Engine list is stored at `~/.config/hukiime/engines.toml`:

```toml
[[engine]]
cin  = "/path/to/dayi3.cin"
toml = "/path/to/dayi3.toml"   # optional
icon = "dayi3"                  # stem of a PNG in ~/.config/hukiime/icons/
```

Manage engines with `hukiime-ctl`:

```bash
hukiime-ctl list
hukiime-ctl add /path/to/table.cin
hukiime-ctl remove 1
```

### Per-engine `.toml` options

```toml
[switching]
style       = "standalone"   # "standalone" | "framework"
toggle_key  = "shift"        # "shift" | "ctrl_space" | "alt"
default_chinese = false

[selection]
selkeys         = ["'", "[", "]", "-", "\\", "\"", "{", "}", "_"]
space_is_index0 = true

[commit]
auto_commit_single = true   # auto-commit when only one candidate
auto_full_up       = true   # auto-commit on full key sequence

[ui]
candidate_layout = "vertical"   # "horizontal" | "vertical"
```

---

## Key Bindings (Linux, standalone mode)

| Key | Action |
|-----|--------|
| Shift (tap) | Toggle Chinese / English |
| Ctrl+Space | Toggle Chinese / English |
| Ctrl+Shift | Cycle engines |
| PgUp / PgDn | Previous / next candidate page |
| Space | Select first candidate (when `space_is_index0 = true`) |
| ESC | Cancel composition |

---

## Tray icon

<!-- Screenshot: tray icon showing 中/EN -->
<!-- ![tray](docs/tray.png) -->

Place PNG icons at `~/.config/hukiime/icons/{stem}.png` (22×22 recommended).
The icon stem comes from the `icon` field in `engines.toml`.
Falls back to a Cairo-rendered text icon if no PNG is found.

---

## Android

![Android keyboard](docs/android.jpg)

- Import `.cin` (and optionally `.toml`) from the **Setup** screen
- Physical keyboard (BT / USB / scrcpy) is supported — compact one-row UI appears automatically
- Shift: tap = one-shot uppercase; long-press = caps lock
- Ctrl+Space / Shift tap = toggle mode on physical keyboard

---

## License

MIT
