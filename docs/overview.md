# hukiime Architecture Overview

## Concept

hukiime is a standalone input method framework with no fcitx5/ibus dependency, targeting cross-platform (Linux / Android / Windows / macOS).
The core engine (input method logic) and the platform layer (keyboard events, UI) are fully separated.

---

## Linux edition

### Component list

```
App (GTK3)          App (Qt6)           App (foot / firefox)
    │                   │                       │
GTK_IM_MODULE       QT_IM_MODULE         zwp_input_method_v2
im-hukiime.so   libhukiime-qt.so         hukiime-wayland
    │                   │                       │
    └───────────────────┴───────────────────────┘
                        │ Unix socket
                   hukiimed  ←──── hukiime-ctl (manages the engine list)
                        │
                  ImeEngine trait
                        │
            TableEngine (.cin table engines such as Dayi)
            ChewingEngine (future: libchewing)
```

### Component descriptions

| Component | Location | Description |
|------|------|------|
| `hukiimed` | `crates/hukiime-cli/src/bin/hukiimed.rs` | Main daemon, manages engine state, handles all client connections |
| `hukiime-wayland` | `crates/hukiime-cli/src/bin/hukiime-wayland.rs` | Wayland adapter, implements `zwp_input_method_v2` |
| `im-hukiime.so` | `crates/gtk-immodule/im-hukiime.c` | GTK3 IM module, for GTK3 apps |
| `libhukiime-qt.so` | `crates/qt-immodule/` | Qt6 IM plugin, for Qt6 apps |
| `hukiime-tray` | `crates/hukiime-tray/src/main.rs` | System tray icon (SNI protocol), shows the zh/en mode |
| `hukiime-ctl` | `crates/hukiime-cli/src/bin/hukiime-ctl.rs` | CLI tool, manages engines.toml |

### Socket protocol

The daemon communicates with all clients over a Unix socket (`/run/user/1000/hukiime.sock`).

**Client → Daemon:**
- `KeyEvent { key, modifiers }` — key event
- `Activate` / `Deactivate` — focus in / focus out
- `SetChineseMode { chinese }` — toggle Chinese/English
- `NextEngine` — cycle to the next engine
- `GetStatus` / `GetEngines` — query status
- `PageUp` / `PageDown` — page through candidates

**Daemon → Client:**
- `Commit { text }` — send text to the app
- `Preedit { text }` — update the composition area
- `ShowCandidates { candidates }` — show candidates (current page, at most 10)
- `ModeChanged { chinese }` — mode change notification
- `Config { selkeys, space_is_index0 }` — sync adapter config (sent on Activate)
- `Reset` — clear the composition buffer
- `None` — trailing sentinel (the last response of each request)

### Config files

```
~/.config/hukiime/
├── engines.toml          # engine list
├── icons/
│   └── *.png             # custom icons per engine
└── tables/
    ├── dayi3.cin         # input method table (hukiime-ctl add copies it automatically)
    └── dayi3.toml        # input method config
```

**engines.toml format:**
```toml
[[engine]]
cin  = "/home/user/.config/hukiime/tables/dayi3.cin"
toml = "/home/user/.config/hukiime/tables/dayi3.toml"  # optional
icon = "dayi3"            # maps to icons/dayi3.png, optional
```

### Build and install

```bash
# build
cargo build --release -p hukiime-cli -p hukiime-tray

# install the binaries
sudo cp target/release/hukiimed target/release/hukiime-wayland \
        target/release/hukiime-ctl target/release/hukiime-tray /usr/bin/

# build and install the GTK3 module
cd crates/gtk-immodule
make && sudo install -m 755 im-hukiime.so \
  /usr/lib/x86_64-linux-gnu/gtk-3.0/3.0.0/immodules/
sudo /usr/lib/x86_64-linux-gnu/libgtk-3-0/gtk-query-immodules-3.0 --update-cache

# build and install the Qt6 module
cd crates/qt-immodule
cmake -B build -DCMAKE_BUILD_TYPE=Release && cmake --build build
sudo install -m 755 build/libhukiime-qt-immodule.so \
  /usr/lib/x86_64-linux-gnu/qt6/plugins/platforminputcontexts/

# or just package it as a .deb
cargo deb -p hukiime-cli
```

### systemd services

```bash
# enable boot autostart
systemctl --user enable hukiimed hukiime-wayland hukiime-tray

# everyday operations
systemctl --user start/stop/restart hukiimed hukiime-wayland hukiime-tray
```

The service files live at `/usr/lib/systemd/user/` (after install) or `pkg/systemd/` (in the source tree).

### Per-app setup

| App type | Setup |
|---------|---------|
| GTK3 app | `GTK_IM_MODULE=hukiime` |
| Qt6 app | `QT_IM_MODULE=hukiime` |
| foot / Firefox | no extra setup needed (native Wayland) |
| terminator | Preferences → Profiles → Command → add `GTK_IM_MODULE=wayland` |
| Remmina | recommend running with `GTK_IM_MODULE=wayland remmina` |

---

## Android edition

### Architecture

The Android edition has **no daemon**; the engine is embedded directly inside the IME service, calling Rust via JNI.

```
System keyboard events / touch
        │
  HukiimeIME (InputMethodService)
        │
  DayiKeyboardView ──── CandidateBarView
        │
  RustEngine (JNI)
        │
  libhukiime_android.so
        │
  ime-core / cin-parser / sidecar (Rust)
```

### Component descriptions

| Component | Location | Description |
|------|------|------|
| `HukiimeIME` | `HukiimeIME.kt` | Main IME service, handles key logic and engine calls |
| `DayiKeyboardView` | `DayiKeyboardView.kt` | Virtual keyboard View, Canvas-drawn, supports the symbol page (1/2↔2/2) |
| `CandidateBarView` | `CandidateBarView.kt` | Candidate strip, supports swipe paging |
| `RustEngine` | `RustEngine.kt` | JNI bridge, calls the Rust engine |
| `SetupActivity` | `SetupActivity.kt` | First-run setup, imports .cin / .toml |
| `libhukiime_android.so` | `jniLibs/arm64-v8a/` | Rust-compiled cdylib |

### Keyboard pages

**Main page (1/2):**
```
 1  2  3  4  5  6  7  8  9  0
 Q  W  E  R  T  Y  U  I  O  P
 A  S  D  F  G  H  J  K  L  ;
 Z  X  C  V  B  N  M  ,  .  /
[1/2][中/EN][⇧][  大易三碼  ][⌫][↵]
```

**Symbol page (2/2):**
```
 1  2  3  4  5  6  7  8  9  0
 !  @  #  $  %  ^  &  *  (  )
 -  =  '  "  `  ~  [  ]  \  /
 _  +  ;  :  <  >  {  }  |  ?
[  2/2  ][        Space       ][⌫][↵]
```
Entering the symbol page auto-switches to EN mode, and is restored on leaving.

### Physical keyboard mode

When a Bluetooth keyboard or scrcpy `--keyboard=uhid` is connected, automatically switch to compact mode: only show the candidate strip, not the virtual keyboard.

### Build

```bash
# 1. build the Rust .so
cargo build --release -p hukiime-android --target aarch64-linux-android

# 2. copy to jniLibs
cp target/aarch64-linux-android/release/libhukiime_android.so \
   android/app/src/main/jniLibs/arm64-v8a/

# 3. build the APK (requires JDK 21)
cd android
export JAVA_HOME="/usr/lib/jvm/java-21-openjdk-amd64"
./gradlew assembleDebug

# APK output location
# android/app/build/outputs/apk/debug/app-debug.apk
```

### First use

1. Install the APK
2. System Settings → Language & Input → enable hukiime
3. Open the hukiime app → import `.cin` (required) and `.toml` (optional)
4. Switch the default input method to hukiime

---

## Engine configuration (Linux)

### Add an engine

```bash
hukiime-ctl add /path/to/dayi3.cin              # toml uses built-in defaults
hukiime-ctl add /path/to/dayi3.cin /path/to/dayi3.toml
hukiime-ctl add --portal                         # GUI file picker
hukiime-ctl list                                 # list all engines
hukiime-ctl remove 1                             # remove engine 1
```

On add, the .cin and .toml are copied automatically into `~/.config/hukiime/tables/`.

### dayi3.toml common settings

```toml
[mode]
mode_key = "="          # key to enter extend mode

[selection]
selkeys = ["'", "[", "]", "-", "\\", "\"", "{", "}", "_"]
space_is_index0 = true  # space selects the 0th candidate

[commit]
auto_commit_single = true   # auto-commit when there is only one candidate
auto_full_up = true         # reserved field, not yet implemented (currently a no-op)

[switching]
style = "standalone"        # standalone = not linked to the system mode
toggle_key = "shift"        # toggle key: shift or ctrl+space
default_chinese = false     # default to English mode
```

---

## Shortcuts (Linux)

| Shortcut | Function |
|--------|------|
| `Shift` lone tap | toggle zh/en mode |
| `Ctrl+Space` | toggle zh/en mode |
| `Ctrl+Shift` | cycle to the next engine |
| `PgUp` / `PgDn` | page through candidates |
| `ESC` | cancel composition |
