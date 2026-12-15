# hukiime IME Framework — Development Guide

This file tells an AI assistant how this project works. Read it before you change code.

This file uses ASD-STE100 (Simplified Technical English). The rules are: short sentences,
active voice, simple present tense, and one idea in each sentence. Chinese names and real
program output stay as they are.

---

## 1. Project Overview

hukiime is a Chinese input method (IME) framework. It runs on Linux Wayland today.
The author is Huki (虎崎). The main input method is Dayi 3-key (大易三碼). The user types
three keys to make one character.

The project has four goals:

1. Run the IME in one daemon. Do not depend on fcitx5 or ibus.
2. Run on many platforms: Linux, Windows, macOS, iOS, Android.
3. Keep the input rules in one place. Each platform gets a thin adapter.
4. Read the input table from a `.cin` file. Do not put a table in the source code.

---

## 2. Terms

| Term | Meaning |
|---|---|
| engine | The Rust code that turns keys into characters (`ime-core::TableEngine`). |
| adapter | The platform code. It gets key events from one toolkit and talks to the engine. |
| daemon | `hukiimed`. It holds the engines and serves the adapters. |
| client connection | One socket between one adapter and the daemon. |
| buffer | The keys the user typed but has not committed yet. |
| candidate | A character the user can choose. |
| selection key (selkey) | A key that chooses a candidate. |
| root key | A key that adds a component to the buffer. |
| preedit | The text in the composition area before commit. |
| page | One screen of candidates. One page holds 10 candidates. |
| mode | Chinese mode or English mode. |
| batch | A group of JSON lines the daemon sends at one time. |
| bypass adapter | An adapter that puts the engine inside its own process. Android and macOS use this method. There is no daemon and no socket. |

---

## 3. Project Structure

```
hukiime/
├── crates/
│   ├── cin-parser/          # Read the .cin input table
│   ├── sidecar/             # IME behavior settings (TOML)
│   ├── ime-core/            # ImeEngine trait + TableEngine state machine
│   ├── hukiime-cli/
│   │   └── src/bin/
│   │       ├── hukiimed.rs          # The daemon (socket server)
│   │       └── hukiime-wayland.rs   # Wayland adapter
│   ├── hukiime-socket/      # Socket protocol (daemon ↔ adapter)
│   ├── hukiime-wayland/     # zwp_input_method_v2 adapter
│   ├── hukiime-test/        # Socket test tool
│   ├── hukiime-tray/        # System tray icon (SNI)
│   ├── hukiime-android/     # Android JNI bridge (cdylib)
│   ├── hukiime-macos/       # macOS FFI bridge (cdylib, C ABI)
│   ├── gtk-immodule/        # GTK3 IM module (C)
│   │   ├── im-hukiime.c
│   │   └── Makefile
│   ├── qt-immodule/         # Qt6 IM module (C++)
│   │   ├── hukiime_input_context.h
│   │   ├── hukiime_input_context.cpp
│   │   ├── hukiime_plugin.cpp
│   │   ├── hukiime.json
│   │   └── CMakeLists.txt
│   └── xim-immodule/        # XIM server for X11 / XWayland / Wine (C, libxcb-imdkit)
│       ├── im-hukiime-xim.c
│       ├── test_xim_client.c
│       └── Makefile
└── macos/                   # macOS IMKit adapter (Swift)
    ├── Makefile
    ├── Resources/Info.plist
    └── Sources/             # 7 Swift files, about 840 lines
```

The `master` branch has 13 crates and the `macos/` Swift adapter. Branch `macos-imkit` merged
into `master` on 2026-10-14.

---

## 4. Branch Strategy

- `main` — clean history, ready for a GitHub release.
- `master` — daily development.
- `macos-imkit` — the macOS IMKit adapter. It merged into `master` on 2026-10-14 (historical).
- `windows-dev` — the Windows TSF adapter.

When a feature is stable, squash the commits and merge to `main`.

---

## 5. Architecture

### 5.1 Data flow (Linux)

```
App (GTK3)                App (Qt6)              App (foot / terminator / GTK4)   App (X11 / Wine)
   | GTK_IM_MODULE=hukiime   | QT_IM_MODULE=hukiime   | GTK_IM_MODULE=wayland        | XMODIFIERS=@im=hukiime-xim
   v                         v                        v                              v
im-hukiime.so           libhukiime-qt-immodule.so  Hyprland compositor            im-hukiime-xim (XIM server)
   | Unix socket           | Unix socket              | zwp_input_method_v2          | Unix socket
   +-----------------------+-----------------+--------+------------------------------+
                                             v
                                        hukiimed (daemon)
                                             v
                                      trait ImeEngine
                                             v
                              TableEngine (Dayi) / ChewingEngine (future)
```

### 5.2 Data flow (Android and macOS — bypass)

The engine runs inside the IME process. There is no daemon and no socket.

```
Android:  InputMethodService (Kotlin) --JNI (11 natives)--> libhukiime_android.so --> TableEngine
macOS:    IMKInputController (Swift)  --C ABI (13 exports)--> libhukiime_macos.dylib --> TableEngine
```

### 5.3 Socket protocol

Client → daemon (`ClientMessage`):

- `KeyEvent { key, modifiers }` — one key press.
- `Activate` — an input field got focus.
- `Deactivate` — an input field lost focus.
- `SetChineseMode { chinese: bool }` — the framework changes the mode.
- `PageUp` — show the previous page of candidates.
- `PageDown` — show the next page of candidates.
- `NextEngine` — go to the next engine.
- `GetEngines` / `GetStatus` — ask for the engine list or the current state.

Daemon → client (`ServerMessage`):

- `Commit { text }` — send text to the application.
- `Preedit { text }` — update the composition area.
- `ShowCandidates { candidates }` — show one page of candidates (10 at most).
- `ModeChanged { chinese }` — the mode changed.
- `DeleteSurrounding { offset, nchars }` — delete text around the cursor. A negative offset means Backspace. Offset 0 means Delete.
- `Config { selkeys, space_is_index0 }` — the daemon sends this on `Activate` to sync the adapter.
- `EngineChanged { index, ime_name, chinese, icon }` — the engine changed.
- `EngineList { engines }` — answer to `GetEngines`.
- `Reply` — a batch marker. It has no payload. A client never applies it.
- `None` — the end-of-batch marker. Do nothing.

### 5.4 Batch wire format

The reply-marker protocol replaces the older "bare `None` sentinel" rule.

The daemon always sends a **batch**. A batch is a group of `ServerMessage` JSON lines. The
last line is always `{"type":"none"}`. There are two kinds of batch:

- A **reply batch** answers the request the client just sent. The first line is
  `{"type":"reply"}`. Then the payload lines follow. Then `{"type":"none"}`.
- A **push batch** starts on its own, for example when the tray changes the mode or when the
  daemon reloads a table. The first line is a payload line. There is no `reply` line. Then
  `{"type":"none"}`.

A client must read one whole batch at a time. It must stop only after it reads a batch that
starts with `reply`. It must apply a push batch and then keep waiting. This rule stops a push
batch from taking the place of a reply. That mistake made every answer arrive one key late
(B36).

All three Linux adapters follow this rule:

- Wayland adapter: `SocketClient::read_reply()` waits for a reply. `drain_pushes()` uses
  `poll(fd, 0)` to take pushes that arrived early.
- GTK3: `read_and_apply_reply()` in `im-hukiime.c`.
- Qt6: `readOneBatch(bool *is_reply)` and the `sendMessage()` loop in
  `hukiime_input_context.cpp`. The code judges `is_reply` from the first **complete line**,
  not from the first `recv()` result.

---

## 6. Key Design Decisions

### 6.1 The `.cin` file

`cin-parser` reads these directives:

- `%selkey` — the list of selection keys. The parser puts them in `CinTable.selkey`.
- `%space_style` — a gcin extension. Value 1 means Space selects candidate 0 (Dayi, Boshiamy).
  Value 2 means Cangjie behavior.

The `.cin` file has higher priority than the `.toml` file. In `hukiimed.rs`, after the code
reads both files:

```rust
if !table.selkey.is_empty() { config.selection.selkeys = table.selkey.clone(); }
if let Some(space_style) = table.space_style { config.selection.space_is_index0 = space_style == 1; }
```

### 6.2 The sidecar file (`dayi3.toml`)

```toml
[mode]
mode_key = "="

[selection]
selkeys = ["'", "[", "]", "-", "\\", "\"", "{", "}", "_"]
space_is_index0 = true

[commit]
auto_commit_single = true

[switching]
style = "standalone"
toggle_key = "shift"
default_chinese = false
```

### 6.3 Dayi 3-key behavior

1. **Extend mode.** The `=` key starts extend mode. The selection keys still work as selectors.
2. **Ambiguity.** If candidates exist and a longer entry also exists, the engine waits. Space
   confirms the sequence.
3. **Implicit selection.** When the candidate window is open and the user presses a root key,
   the engine commits the first candidate. That key then starts the next character.
4. **A key can be both a selkey and a root key.** `'` is selection key index 1 and also the Hao
   radical root. If the buffer plus `'` is still a valid entry, the engine **extends the buffer
   first**. Extension wins over selection (B4, B25). This follows gcin, xcin, and PIME.

### 6.4 Engine state machine

```
Idle → Composing → Ambiguous ⇄ CandidateOpen → Idle
Any state + ESC → Idle
```

### 6.5 Pagination

- `ClientState` holds `all_candidates: Vec<String>` and `candidate_page: usize` (B20).
- `PAGE_SIZE = 10`. `ShowCandidates` sends only the current page.
- When the user presses a selkey and `candidate_page > 0`, the daemon adds the page offset:
  `abs_idx = candidate_page * PAGE_SIZE + rel_idx`.
- The daemon clears `all_candidates` on `Commit`, `Reset`, and `Activate`.
- PgUp is evdev 104. PgDn is evdev 109. An X11 keycode is the evdev code plus 8.

### 6.6 Wayland adapter: key routing

The adapter decides the route **before** it sends anything:

```
Ctrl+Space                                   → change mode (SetChineseMode), consume the key
Any other Ctrl or Alt combo                  → forward (vk), press + repeat + release
Shift key (tap = press + release only)       → send to the daemon (mode toggle)
Shift key (held = repeat fires)              → modifier only, cancel the tap
English mode                                 → forward (vk), all keys
PgUp / PgDn                                  → ClientMessage::PageUp / PageDown to the daemon
Chinese mode + root key or selkey            → daemon (initial press only, skip repeat)
Chinese mode + BS/Enter/ESC/Del/Space + composing → daemon
Chinese mode + those keys + not composing    → forward (vk)
Other keys (arrows, Tab, Caps, and similar)  → forward (vk), press + repeat + release
```

Implementation notes:

- `keys_down: HashSet<u32>` keeps the physical key state. The code uses it to detect repeat.
- `forwarded_keys: HashSet<u32>` records the route chosen at the initial press. Repeat and
  release events follow the same route. **Do not clear this set on `Activate` or `Deactivate`.**
- The code updates Ctrl and Alt state immediately from Key events (keycodes 29, 97, 56, 100).
- `ctrl_held` also checks the `cur_mods` bits. The compositor sends those bits in a snapshot at
  event time. This makes detection reliable.
- `pending_forward` keeps `(time, key, state, mods_snapshot)`. The code sends the modifiers to
  the virtual keyboard before each key.
- `mods_locked` comes from Modifiers events and is part of `cur_mods`. This fixes Caps Lock.
- The daemon gets only the initial press. It never gets a repeat or a release.
- The adapter clears `keys_down` on `Activate`.

### 6.7 Cursor rectangle

The compositor controls the position of `zwp_input_popup_surface_v2`. The application sends
`set_cursor_rectangle` to the compositor through `zwp_text_input_v3`. The compositor then puts
the popup in the right place. The adapter does not need extra code for this.

### 6.8 Wayland notes

- **Keycode:** `zwp_input_method_keyboard_grab_v2` gives an **evdev code**, not an X11 keycode.
  X11 keycode = evdev code + 8. The `wev` tool shows the X11 keycode. **Do not subtract 8.**
- **Done event:** the Hyprland version has **no serial parameter**. This differs from the
  protocol specification.
- **Grab timing:** create the keyboard grab in the `Done` event, not in `Activate`.
- **Never block the event loop:** put socket work in a pending queue. Process it after
  `blocking_dispatch` returns.
- **`delete_surrounding_text` does not work in terminals.** Use `zwp_virtual_keyboard_v1` to
  send a real Backspace or Delete keycode.
- **Protocol XML:** use the Hyprland copies:
  `/home/huki/Debian-Hyprland/build/src/Hyprland/protocols/input-method-unstable-v2.xml`
  Also include `text-input-unstable-v3.xml`.

### 6.9 Application setup

- **terminator:** set `GTK_IM_MODULE=wayland` in Preferences → Profiles → Command → environment.
- **firefox:** works through `zwp_text_input_v3` and `hukiime-wayland`. No extra setup is needed.

---

## 7. Running

```bash
# Development (two terminals)
cargo run -p hukiime-cli --bin hukiimed -- \
  crates/cin-parser/tests/data/dayi3.cin \
  crates/sidecar/tests/data/dayi3.toml
cargo run -p hukiime-cli --bin hukiime-wayland

# Install the GTK3 module
cd crates/gtk-immodule
make && sudo install -m 755 im-hukiime.so \
  /usr/lib/x86_64-linux-gnu/gtk-3.0/3.0.0/immodules/
sudo /usr/lib/x86_64-linux-gnu/libgtk-3-0/gtk-query-immodules-3.0 --update-cache

# Install the Qt6 module
cd crates/qt-immodule
cmake -B build -DCMAKE_BUILD_TYPE=Release
cmake --build build
sudo install -m 755 build/libhukiime-qt-immodule.so \
  /usr/lib/x86_64-linux-gnu/qt6/plugins/platforminputcontexts/

# Use the Qt6 module
QT_IM_MODULE=hukiime <qt-app>

# Install the XIM server (X11 / XWayland / Wine)
cd crates/xim-immodule
make                                    # builds im-hukiime-xim + test_xim_client
sudo install -m 755 im-hukiime-xim /usr/local/bin/
DISPLAY=:1 im-hukiime-xim &             # start the XIM server (the daemon must run first)
XMODIFIERS=@im=hukiime-xim <x11-app>    # run an X11 app
DISPLAY=:1 ./test_xim_client            # automatic E2E test (no xdotool needed)

# systemd (production)
systemctl --user start hukiimed hukiime-wayland
systemctl --user stop hukiimed hukiime-wayland
systemctl --user restart hukiimed hukiime-wayland
systemctl --user status hukiimed hukiime-wayland

# Rebuild after a release
cargo build --release -p hukiime-cli -p hukiime-tray
systemctl --user restart hukiimed hukiime-wayland hukiime-tray

# Many engines
hukiime-ctl add /path/to/dayi3.cin               # toml is optional; built-in defaults are used
hukiime-ctl add /path/to/dayi3.cin /path/to/dayi3.toml  # with an explicit toml
hukiime-ctl list
hukiime-ctl add --portal   # GUI file picker through zenity (the toml choice can be cancelled)
hukiime-ctl remove 1

# Service files
~/.config/systemd/user/hukiimed.service
~/.config/systemd/user/hukiime-wayland.service
~/.config/systemd/user/hukiime-tray.service
```

`hukiime-wayland` stops cleanly on SIGTERM. It keeps the keyboard grab until the user releases
every held key, for at most 3 seconds. So `systemctl --user restart` is safe.

---

## 8. Work Completed

This section is a record. Each entry states what the code does now. Bug entries use four
labels: **Problem**, **Cause**, **Fix**, and **Test**.

### 8.1 First release (before 2026-05-11)

- [x] `CinParser` + `TrieNode` (prefix lookup, ambiguity detection).
- [x] Sidecar schema (TOML).
- [x] `ImeEngine` + `TableEngine` state machine.
- [x] `hukiime-test` test tool.
- [x] Unix socket server + `SwitchingManager`.
- [x] GTK3 IM module (`im-hukiime.so`).
- [x] `zwp_input_method_v2` (foot, terminator on native Wayland).
- [x] Implicit selection (`CommitAndCompose`).
- [x] Shift changes the Chinese/English mode.
- [x] Backspace and Delete through `zwp_virtual_keyboard_v1`.
- [x] Arrow keys, Tab, Home, and End are forwarded to the application.
- [x] Enter passes through.
- [x] Candidate window on Wayland (`zwp_input_popup_surface_v2` + cairo).
- [x] Candidate window on GTK3 (`GtkWindow` popup).
- [x] terminator and firefox work.
- [x] Ctrl/Alt combinations pass through.
- [x] Shift + symbol gives the right character (`linux_keycode_to_char` takes a shift parameter).
- [x] The Wayland adapter keeps `composing` and `chinese_mode` state.
- [x] English mode: forward every key directly.
- [x] Key repeat detection (`keys_down` HashSet). The daemon gets only the initial press.
- [x] Ctrl/Alt state updates immediately from Key events. This fixed a timing error.
- [x] Shift tap detection: a lone tap changes the mode; a held Shift is a modifier only.
- [x] Sticky routing (`forwarded_keys` HashSet): repeat and release follow the first press.
- [x] Ctrl+A / Ctrl+F no longer send many keys.
- [x] `selkeys` and `space_is_index0` come from the `.cin` file first, then the `.toml` file.
- [x] `ServerMessage::Config` is sent on `Activate`. This syncs the adapter's selkeys and
      `space_is_index0`.
- [x] `CandidateWindow` uses the selkeys from the daemon `Config` message.
- [x] `im-hukiime.c` handles the `Config` message, Shift tap, and PgUp/PgDn.
- [x] systemd user services start `hukiimed` + `hukiime-wayland`.
- [x] Default mode is English (`default_chinese = false`).
- [x] Page up/down for more than 10 candidates (page offset on selkey press).
- [x] Cursor rectangle works through `zwp_input_popup_surface_v2`.
- [x] Qt6 IM module (`QPlatformInputContext` plugin).
- [x] Caps Lock fix: `mods_locked` is part of `cur_mods` for the virtual keyboard.

### 8.2 2026-05-11 — Android IME

- [x] Android IME (`InputMethodService`). No daemon, no socket.
  - [x] Rust JNI bridge (`crates/hukiime-android`, cdylib).
  - [x] `SetupActivity`: the user imports a `.cin` file and a `.toml` file. Neither file is in
        the package, because of licensing.
  - [x] `DayiKeyboardView`: a canvas keyboard in the OkidoKey style.
    - The layout follows the physical key positions for the selkeys.
    - In Chinese mode each key shows a large letter and a radical hint. The hint comes from the
      engine at run time.
    - In English mode each key shows only the letter. Shift is one-shot on tap and caps-lock on
      long press.
    - Both modes have a Tab key. The view gives haptic feedback.
    - Keyboard height = 40% of the screen height (responsive).
  - [x] `CandidateBarView`: a strip with pages. A swipe changes the page. ◀/▶ buttons and an
        n/N counter show the position.
  - [x] Page-aware selkey commit: `page * 10 + relIdx`, committed without the engine.
  - [x] When the engine is idle (no preedit), Backspace and Space go to the input connection.
- [x] Code cleanup: all comments and logs are in English. Dead code was removed.

### 8.3 2026-05-12

- [x] Android: physical keyboard support (compact UI, `onKeyDown`/`onKeyUp`, Ctrl+Space and
      Shift tap change the mode).
- [x] Android: Shift key — tap is one-shot, long press is caps lock, shifted symbols do not go
      to the engine.
- [x] Android: the IME name shows on the space bar (`%tcname`/`%cname` from the `.cin` file).
- [x] ime-core: `auto_commit_single` also works in the Ambiguous state. Space commits the only
      candidate.
- [x] Ctrl+Space changes the mode in the Wayland adapter (`SetChineseMode`), the GTK3 module,
      and the Qt6 module.
- [x] Android: physical keyboard candidates (Bluetooth, or `scrcpy --keyboard=uhid`).
  - `onEvaluateInputViewShown()` always returns true. A one-row compact keyboard is always
    shown.
  - Samsung One UI 7 does not call `onCreateCandidatesView` / `setCandidatesViewShown`. The fix
    puts the candidates in the always-visible input view.
  - Navigation keys (arrows, Home, End, ForwardDel) go straight to the `InputConnection` when
    the engine is not composing.
  - DPAD counter-rotation in landscape: the ROTATION_90/270 mappings are the inverse of what you
    expect. Android applies its own rotation, so the adapter must invert it.
- [x] Android: `CandidateBarView` physical-keyboard mode — one row with a [中/EN] button, the
      IME name (Chinese mode only), and the candidates. Tapping [中/EN] changes the mode.

### 8.4 2026-05-13

- [x] Android: landscape keyboard height went from 35% to 58% of the screen height. The keys are
      about 1.6× taller in landscape.
- [x] ime-core: the Ambiguous state shows candidates at once. It no longer waits for Space.
  - `evaluate()` returns `ShowCandidates` for the `(false, true)` case, not `UpdatePreedit`.
  - `handle_ambiguous()`: with `space_is_index0`, Space commits the first candidate. Selkeys
    select a candidate. An out-of-range selkey extends the buffer instead. This handles the
    selkey/root conflict. Root keys still extend the buffer.
  - (B25, 2026-08-30) A selkey now extends the buffer first when a valid longer entry exists.
    So `=--` is typable. The wording above about selection first is no longer true.
  - The `ImeEngine` trait gained `preedit() -> String`. `TableEngine::preedit()` is now named
    `format_preedit()` inside the crate.
  - `server.rs`: removed the extra single-candidate auto-commit in the `ShowCandidates` handler.
    The engine already does this through `auto_commit_single`. The handler also sends `Preedit`
    with `ShowCandidates`, so the desktop composition text stays visible.
- [x] Android: added the `preedit()` JNI method. `handleOutput(Candidates)` sets the preedit, so
      the Ambiguous state shows the buffer key names in the composition area.
- [x] Android: fixed Backspace and Enter in the Ambiguous state with no preedit. The code now
      checks `eng.candidates().isEmpty()`, not only `preeditText.isEmpty()`.

### 8.5 2026-05-14 — the `None` end-of-batch marker

- [x] The server adds `{"type":"none"}` after the answers to each request.
  - Every client stops at the marker instead of waiting for a read timeout.
  - This removed the double-press error on focus change. GTK3 used to block 400 ms on
    focus_out + focus_in.
  - The 5-second `SO_RCVTIMEO` stays as a last resort (daemon crash detection).
  - GTK3 (`im-hukiime.c`), the Wayland adapter (`lib.rs`), and the Qt6 module were updated.
- [x] Wayland adapter: the keyboard grab stays across Deactivate/Activate cycles.
  - Releasing the grab on Deactivate opened a short window. Physical keys (for example F2) were
    lost in that window.
  - Keys in the same batch as Deactivate now go to the virtual keyboard when `!state.active`.
    They are no longer dropped.
  - The adapter creates the grab once, in the first `Done` event, and never releases it. When the
    IME is inactive, keys pass through the virtual keyboard.

### 8.6 2026-05-14 — Windows portability

- [x] The socket layer works on more than one platform.
  - `hukiime-socket`: `#[cfg(unix)]` uses `UnixListener`; `#[cfg(windows)]` uses `TcpListener`
    (port 51423).
  - `handle_client` is generic over `AsyncRead + AsyncWrite`.
  - The `libc` dependency moved to `[target.'cfg(unix)'.dependencies]`.
  - `hukiime-cli`: the `hukiime-wayland` dependency moved to `[target.'cfg(unix)'.dependencies]`.
- [x] Windows TSF skeleton (`crates/win-tsf`, branch `windows-dev`).
  - `lib.rs`: DLL entry points (`DllGetClassObject`, `DllCanUnloadNow`, `DllRegisterServer`,
    `DllUnregisterServer`) and GUIDs.
  - `class_factory.rs`: the `IClassFactory` implementation.
  - `text_service.rs`: `ITfTextInputProcessorEx` + `ITfKeyEventSink` skeleton; key routing and
    daemon calls.
  - `socket.rs`: a synchronous `DaemonClient` (TCP loopback, same `None` end-of-batch rule).
  - `registration.rs`: registry + `ITfInputProcessorProfiles` registration for zh-TW
    (LCID 0x0404).
  - Preedit (`ITfComposition`) and the candidate window (Win32 popup) are still TODO.

### 8.7 2026-05-19 — tray and many engines

- [x] System tray icon (SNI through zbus). Cairo draws a "中"/"EN" icon, 22×22. The tray calls
      `GetStatus` every 250 ms.
  - `crates/hukiime-tray/` + `~/.config/systemd/user/hukiime-tray.service`.
  - Left click: change the Chinese/English mode (`SetChineseMode`). Right click: go to the next
    engine (`NextEngine`).
  - PNG icon support: the code looks for `~/.config/hukiime/icons/{stem}.png`, then
    `~/Projects/hukiime/icons/{stem}.png`.
  - If no PNG exists, the tray draws the text icon.
- [x] Many engines.
  - `~/.config/hukiime/engines.toml`: an `[[engine]]` array with `cin`, `toml`, and `icon`
    fields.
  - `hukiimed` reads `engines.toml` when it exists. Otherwise it uses the command-line
    arguments.
  - `ClientMessage::NextEngine` / `GetEngines`; `ServerMessage::EngineChanged` / `EngineList`.
  - `ServerMessage::Status` gained `engine_index`, `ime_name`, and `icon` (serde default keeps
    old clients working).
  - `ServerState` now holds `Vec<EngineSlot>` with `current: usize`.
  - `SetChineseMode` now works in every switching style. This fixed Ctrl+Space in Standalone
    mode.
- [x] `hukiime-ctl` command-line tool (add / list / remove).
  - `add <cin> [toml]`: the toml file is optional. Without it the tool uses built-in defaults.
    The tool appends to `~/.config/hukiime/engines.toml` and looks for an icon in `icons_dirs()`.
  - `add --portal`: uses the zenity GUI file picker. The toml choice can be cancelled; cancel
    means "no toml".
  - `list`: reads `engines.toml` and prints index / path / icon.
  - `remove <n>`: removes entry n from `engines.toml`.
- [x] `EngineEntry.toml` is `Option<PathBuf>`. The `toml` field in `engines.toml` is optional.
      `hukiimed` uses an empty string, which gives the default `SidecarConfig`.

### 8.8 2026-05-20 — mode popup and tray

- **Problem:** Ctrl+Space showed no popup, and the tray did not update.
- **Cause:** serde could not serialize `ClientMessage::SetChineseMode(bool)`. An
  internally-tagged enum cannot carry a newtype variant with a primitive. `serde_json::to_string()`
  returned `Err`, and the code dropped the message in silence. The daemon never received it.
- **Fix:** changed the variant to `SetChineseMode { chinese: bool }`. serde now produces valid
  JSON.
- **Also:** the mode popup is now delayed (`pending_popup: Option<String>`). It shows after the
  user releases Ctrl. `zwp_input_popup_surface_v2` uses the text-input cursor rectangle, which is
  not reliable while Ctrl is held. `ModePopup::show()` always destroys and re-creates the surface
  so the compositor places it again.

### 8.9 2026-08-29 — Shift + a printable key

- **Problem:** in Chinese mode, Shift + a letter, digit, or symbol did not give the shifted
  character while the engine was composing.
- **Rule now:** Shift + a printable key commits the shifted character and clears the buffer. This
  happens even when the candidate window is open. Example: Shift + `[` gives `{`; Shift + `A`
  gives `A`. This is the normal gcin/xcin/PIME rule, not a PIME-only rule.
- **Fix (daemon):** in `server.rs`, the Chinese-mode branch first tests
  `modifiers.shift && !key.is_ascii_control() && !key.is_whitespace()`. This test comes before
  candidate and selkey handling. Whitespace stays in the control-key path.
- **Fix (`switching.rs`):** `is_shift_only()` now tests `is_ascii_control()` instead of comparing
  with the exact `'\x00'`. A printable character is never a lone-Shift toggle, even with the shift
  modifier. A unit test checks that Shift+A does not change the mode.
- **Fix (adapters):** the adapters send shifted symbols with `modifiers.shift: true` on the daemon
  path. GTK3 (`im-hukiime.c`) and Qt6 (`hukiime_input_context.cpp`) already did this. The Wayland
  adapter now sends `effective_shift` in the daemon `KeyEvent`. It used to send `shift: false`.

### 8.10 2026-08-30 — B25: `=--` was not typable

- **Problem:** in Ambiguous state, a selkey selected a candidate before it could extend the
  buffer. This is the opposite of the Composing rule (B4). `=-` has 10 candidates
  (`─└┴┘├│┤┌┬┐`) and also has the longer entry `=--`. Pressing `-` again (selkey 3, and
  `space_is_index0` gives abs index 4, which is in range) selected the 5th `=-` candidate (┤) and
  committed it. The user could never reach `=--`.
- **Cause:** `handle_ambiguous()` tested candidate selection **before** buffer extension.
  `handle_composing()` (B4) tests extension **first**. The two states did not agree.
- **Fix (ime-core):** `handle_ambiguous()` now tests extension first: extend when
  `is_valid_prefix(buffer + key)`; otherwise select an in-range candidate; otherwise take the key
  and keep the buffer (never `Reset`). This matches B4 in Composing, Ambiguous, and CandidateOpen.
- **Why `=-` still worked before:** `=` has one candidate (`區`), so `-` (abs 4) was out of range
  and the code extended the buffer. The error appeared only when the buffer was `=-` (10
  candidates) and `-` landed in range.
- **Test:** ime-core tests 22/22 (2 new B25 cases: `=-` + `-` extends; `=-` + `'` still selects).
  The whole workspace builds and passes.

### 8.11 2026-08-30 — B24: selkeys did not work in extend mode

- **Problem:** `=1` gives `[１,Ⅰ,〡,①,⑴,⒈,ⅰ]`. Pressing `'`, `[`, `]`, `-`, or `"` returned `Reset`
  and cleared the buffer. The same happened for `=2`, `=3`, `=8`, and every other `=` + digit.
- **Cause:** `TableEngine` had `!self.in_extend_mode()` tests in `handle_ambiguous()` and
  `handle_composing()`. They forbade selkey selection when the buffer started with the mode key.
  The code then took the key and called `do_reset()`. `handle_candidate_open()` had no such test.
  That is why `=11` + `'` worked but `=1` + `'` did not.
- **Fix (ime-core):** removed both tests and the unused `in_extend_mode()`. A selkey now selects
  when the index is in range, in every state. An out-of-range selkey extends the buffer when
  `is_valid_prefix` (B4 rule); otherwise the code takes the key and keeps the buffer — never
  `Reset`. Before: `=1{` cleared the buffer. Now: the buffer stays.
- **Accepted trade-off:** `='` now commits 區 (selkey index 0) instead of resetting. `=--` + `'`
  commits ＿. The Dayi table has no `=x{` / `=x}` / `=x_` three-key entries, so no real entry is
  lost.
- **Test:** ime-core tests 20/20 (18 + 2 new B24). The whole workspace builds and passes.

### 8.12 2026-08-30 — B17: Android JNI double release

- **Problem:** the same native engine pointer could be released twice.
- **Fix (Rust, `hukiime-android`):** `FREED: LazyLock<Mutex<HashSet<usize>>>` records released
  pointers. `destroy` is now idempotent, so a second call is safe.
- **Fix (Kotlin):** `RustEngine` implements `AutoCloseable`. `Cleaner.create().register(this) {
  cleanerHolder.clean() }` uses the holder pattern: the action captures `CleanerHolder(ptr)`, never
  `this`. `close()` calls `cleanable.clean()`, which is idempotent.
- **Also:** the JNI release function is now a **static** `external` in the `companion object`, named
  `destroyNative`. A nested class cannot reach a private instance external function. The Rust
  function is `Java_com_hukiime_ime_RustEngine_destroyNative`.

### 8.13 2026-08-30 — B23: Android ABIs and library load

- [x] jniLibs now contains arm64-v8a, armeabi-v7a, and **x86_64** (emulator). All use minSdk 21,
      which matches the app minSdk 26.
- [x] `System.loadLibrary` is inside try/catch. A failure is delayed to the first JNI call.
      `HukiimeIME.tryLoadEngine()` catches it through `rustEngineOrNull()`. The engine stays null,
      the keyboard shows a "not ready" message, and `onCreate` does not crash.

### 8.14 2026-08-31 — B26 and B27: Android took the selkey away from the engine

- **Problem (B26):** on Android with a physical keyboard, `=-` did not work at all. With the
  candidate window open, `handleKey` treated every selkey as a page-aware commit **before** the key
  reached the engine. `=` (Ambiguous, one candidate `區`) + `-` (selkey index 3 → abs 4) was out of
  range, so `handleCandidateSelect` did nothing and the key was lost. `=-` was unreachable. The
  touch path had the same error.
- **Cause:** the adapter's selection test had **no extension check**. The daemon had the B4/B25 rule
  in the engine only. The Kotlin layer went around the engine.
- **Fix (ime-core):** added `ImeEngine::can_extend(key)`. It looks at the buffer only, changes no
  state, and repeats the `is_valid_prefix` tests used in `handle_composing` and
  `handle_ambiguous`. Added the `TableEngine` implementation and the trait documentation.
- **Fix (Kotlin):** the intercept condition is now `candidates.isNotEmpty() && !eng.canExtend(key)`.
  Any key that continues a valid entry goes to the the engine; extension wins over selection. Added
  the JNI `canExtend` and `RustEngine.canExtend()`.
- **Problem (B27):** at page > 0, a selkey or root key always committed a candidate. At page > 0,
  `abs = page*10 + idx` is always in range, so the code committed the wrong (old-page) candidate —
  the B3 class of error — and the user could not start a new sequence.
- **Fix (B27):** the same `canExtend` guard. Any extendable key now reaches the engine in every
  state. Only a true selection commits.
- **Test:** ime-core tests 24/24 (2 new `can_extend` cases: Ambiguous + Composing). The whole
  workspace builds and passes.

### 8.15 2026-08-31 — Android hot reload

- [x] A change to a `.cin` or `.toml` file now takes effect the next time a field gets focus. The
      user does not restart the IME.
  - Rust (`hukiime-android`): extracted `parse_engine()`, used by `create` and by the new
    `Java_..._rebuild()` native. `rebuild` replaces the engine in place. On a parse error it returns
    0 and leaves the old engine in use.
  - Kotlin (`HukiimeIME`): `tryDetectReload()` runs in `onStartInput`. It checks the file mtime
    first (no file read when unchanged), then compares the content, then calls `eng.rebuild()`. On
    success it refreshes keyLabels, imeName, and chineseMode. On failure it keeps the previous
    table. It tracks `loadedCin`/`loadedToml` and their `lastModified` values.
  - `RustEngine`: new `rebuild(cin, toml): Boolean` external and a companion `rebuildNative`.
  - Tests: 2 unit tests in `hukiime-android` (cin overrides are applied and the engine commits; a
    malformed chardef is rejected). ime-core and the workspace pass. Kotlin
    `compileDebugKotlin` and `buildRustLibs` (3 ABIs) pass.

### 8.16 2026-09-01 — B28: `hukiimed` hot reload

- **Problem:** after a change to `engines.toml` or to any `.cin` / `.toml` file, the user had to
  restart the daemon. This replaced Known Issue #3.
- **Fix (`hukiime-socket::ServerState`):** the engine bank is now
  `RwLock<Option<Vec<EngineSlot>>>` with a `AtomicU64` version that only increases. `install(slots)`
  replaces the bank in one step, so a reader always sees a complete set. `snapshot()` and
  `defaults()` give per-client copies.
- **Fix (`ClientState`):** each client keeps `last_version`. Every read-loop iteration (the 500 ms
  `RELOAD_POLL`) calls `reload()`. If the version is old, `reload()` builds every engine again from
  the new bank, **keeps this client's Chinese/English mode and engine index** (clamped), and sends
  any leftover buffer as a `Commit` (this follows `NextEngine`). The server then pushes `Commit`
  (when there is a buffer) + `EngineChanged` + `Config` and keeps serving. No client request is
  needed. `switching.rs` gained `set_config()` to re-sync the per-client `SwitchingConfig`.
- **Fix (`hukiimed.rs`):** a `watch_config` polling task (1 s) checks every watched file
  (`engines.toml` + each `EngineEntry.cin`/`.toml`, or the command-line `.cin`/`.toml` in the old
  mode) with `fs::metadata().modified()` and the file length. On any change it runs `load_slots()`
  again and calls `install()` on success. A failed rebuild **never removes the working bank**: the
  code logs the error and keeps the old set until the next success. This also absorbs half-written
  files. No new dependency: pure polling, works on every platform, and matches the existing 500 ms
  client-poll pattern.
- **Also:** `hukiime-socket::socket_path()` accepts an optional `HUKIIME_SOCKET` environment
  variable. An empty value gives the normal per-uid `run/user` path. This lets a test daemon run on
  its own socket.
- **Adapters:** no change is needed. The Wayland adapter already handles the
  `engine_changed`/`config`/`commit` pushes. GTK3 and Qt6 stop at the `None` marker and ignore
  unknown types.
- **Test:** the workspace builds and `cargo test` passes (3 new `server.rs` tests, including
  `reload_resyncs_client_preserving_mode_and_buffer`). A live isolated-daemon test: a connected
  client pressed `a` on the OLD table (→ preedit); the host rewrote the `.cin`; the client received
  `commit a` + `engine_changed 二版` + `config 二版` **without disconnecting**; then `a` on the NEW
  table gave candidate behavior. The reload ran exactly once. clippy is clean on the changed files.

### 8.17 2026-09-01 — B29 and B30: the mode key `=`

**B29 — `=` was taken away after paging**

- **Problem:** in Chinese mode, after a word with 11 or more candidates went to page 2, pressing
  `=` and then a letter, digit, or symbol gave no `=X` extension. The `=` key was lost. This was a
  shared engine error, so it affected the Android IME (through JNI) and the desktop daemon.
- **Cause:** `handle_ambiguous` treated the mode key (`=`) as a normal "push to buffer + evaluate".
  For a previous word (for example `x` with 12 candidates, so **Ambiguous**), `=` is **not** a
  selkey and `can_extend('=')` is false, so the Android B26 guard did **not** protect it. The engine
  pushed `=` onto the buffer. `x=` is not a valid entry, so `evaluate()` called `do_reset()` and the
  key was lost. The following letter could not form `=a`. `handle_candidate_open` already had a
  mode-key implicit-selection branch (commit candidate 0 and start a new `=` buffer).
  `handle_ambiguous` did not.
- **Fix (ime-core):** added a mode-key implicit-selection branch to `handle_ambiguous`, before the
  selkey branch and after the space/enter tests:
  `if is_mode_key(key) && !candidates.is_empty() { commit candidates[0]; reset_silent;
  buffer.push(key); state = Composing; evaluate → CommitAndCompose }`. This matches
  `handle_candidate_open`.
- **Why this is correct:** `=` is a root that opens a new extended word. It never continues the
  current word. So "select first, then compose" is the gcin/xcin rule. The branch runs only when
  `candidates` is not empty (an Ambiguous word), so a lone `=` from Idle or Composing is unchanged.
- **Test:** `cargo test -p ime-core` 25/25 (new `test_ambiguous_mode_key_implicit_selection`: `x`
  with 11+ candidates, then `=`, returns `CommitAndCompose` with the first candidate and buffer
  `['=']`). Workspace build and tests pass.

**B30 — `==` and `===` showed only 區**

- **Problem:** from an Ambiguous `=`, pressing `=` again committed 區 (B29's implicit selection)
  instead of extending the same word to `==` (10 candidates: ┼ ＝ … × ÷) or `===` (10 candidates:
  η θ …). A shared engine error (Android + desktop).
- **Cause:** B29's mode-key branch tested only `is_mode_key && !candidates.is_empty()`. It had no
  extension test, so `=` `=` took the new-word path instead of the buffer-push path.
- **Fix (ime-core):** the B29 guard gained `&& !self.can_extend(key)`. The code does
  implicit-select-then-compose only when the mode key is **not** a valid continuation of the current
  buffer. Otherwise the normal buffer-push extends the word. `handle_candidate_open` is unchanged:
  in CandidateOpen `can_extend` is always false, so a guard there would do nothing.
- **Test:** `cargo test -p ime-core` 26/26 (new `test_mode_key_extends_same_word`: `=` → `==` →
  `===` each shows 10 real candidates, not 區). Workspace green; clippy clean (the one remaining
  `collapsible_if` warning is in `handle_candidate_open` and was already there).

### 8.18 2026-09-01 — B31: the Android symbol page

- **Problem:** on the Android touch keyboard, the "1/2 symbol page" changed `chinese_mode` to
  English (`symAutoSwitchedToEn`). So the `=` on the symbol page (the Dayi extend key) was treated
  as English and committed directly. The engine never entered extend mode.
- **Fix (Kotlin):** in `DayiKeyboardView.kt`, removed the `symAutoSwitchedToEn` field and the mode
  change on KEY_SYM. The key now only does `symPage = !symPage`.
- **Effect:** in Chinese mode, pressing 1/2 opens the symbol page and `chinese_mode` does not
  change. On the symbol page, `=` enters engine extend mode (candidates 區 ′ " …). Pressed `!`,
  `@` and other shifted symbols on the symbol page still commit directly (the `shiftedSymbols` path
  is unchanged). The physical keyboard is unchanged.

### 8.19 2026-09-01 — B32: Qt6 Shift tap

- **Problem:** (1) the first Shift after focus did not change the mode (Known Issue #5). (2) A false
  toggle: the user held Shift, typed letters, and released Shift; the release was judged to be a
  lone Shift and changed the mode again.
- **Cause (1):** the old code waited for the Shift **release** event to send the NUL sentinel. In Qt,
  the first Shift release after focus often never arrives, or `m_shift_pending` was not set on
  press. So the toggle failed and the user had to press another key first.
- **Cause (2):** in a combo (Shift+A×N) the code cleared only `m_shift_armed`. It did not reset
  `m_tap_pending`, so the release condition was still true and the sentinel was sent again.
- **Fix (crate `qt-immodule`, C++ only; no daemon or engine change):** `HukiimeInputContext` now has
  a `QTimer *m_shift_timer` (350 ms, one shot) and two flags: `m_tap_pending` (Shift pressed, waiting
  for release) and `m_sent_after_arm` (a non-Shift key was pressed after the arm).
  - **Press:** `m_tap_pending = true`, `m_sent_after_arm = false`, `timer.start(350)`.
  - **Any non-Shift key press** while `m_tap_pending`: `m_sent_after_arm = true`, `timer.stop()` —
    this is a combo, so no sentinel on the later release.
  - **Release:** always clears `m_tap_pending`; sends `send_shift_sentinel()` only when
    `!m_sent_after_arm` (a real lone tap).
  - **Timer expiry** (no release arrived and no other key was pressed): sends the sentinel as a
    backup. This fixes Known Issue #5.
  - The release path and the timer path share the `m_tap_pending` test, so the sentinel is never sent
    twice.
- **Behavior:** a lone Shift tap changes the mode. Shift+A×N types A×N and does not change the mode.
  Ctrl/Alt + Shift is a combo and does not change the mode.
- **Test:** `cmake --build build` compiles. A live test in qterminal (with `QT_PLUGIN_PATH` at the
  self-built .so) shows a lone tap changing the mode and a combo not changing it. The Rust workspace
  build and 47 tests pass.
- **Note:** the diagnostic `qDebug` lines (`[hukiime] shift …`) were removed from the production path
  on 2026-10-08.

### 8.20 2026-09-01 — B33: the Qt6 candidate window

- **Problem:** the Qt6 candidate window was a single-row `QLabel` fixed at the bottom-center of the
  screen.
- **Fix:** `showCandidates(const QStringList &candidates)` now draws one `QFrame` row per candidate
  (selkey label + candidate text). Slot 0 is `␣` when `space_is_index0` is true. The window uses a
  dark background, light text, rounded corners, and `Qt::Popup`.
- **Cursor following:** `cursorAnchorGlobal()` calls
  `QWidget::inputMethodQuery(Qt::ImCursorRectangle)`. This is a public virtual function;
  `QLineEdit`, `QTextEdit`, and other editors override it and return the real cursor rectangle in
  widget coordinates. The code then calls `mapToGlobal`. With no widget, the window goes below the
  center of the main screen. The window prefers the space below the cursor, goes above when it does
  not fit, and stays inside `availableGeometry`.
- **Gotcha:** the first version used the widget's bottom-left corner
  (`mapToGlobal(0, height)`). The candidates then always appeared at the **start of the line**, not
  at the cursor. The Wayland path was correct because the compositor uses `set_cursor_rectangle`.
  The fix uses `inputMethodQuery`.
- **Also:** the `show_candidates` handler now collects the raw candidates in a `QStringList`. The
  label logic moved to the view. The window rebuilds its layout on every update.
- **Test:** `cmake --build build` passes. A minimal Qt6 line-edit app shows the vertical list in the
  right place (qterminal uses the same path).
- **Pitfall found in practice:** `QT_PLUGIN_PATH` must point to the **parent** directory that
  contains `platforminputcontexts/`. Qt's search path is `QT_PLUGIN_PATH + /platforminputcontexts/`.
  A flat directory makes Qt use the old system plugin **without any message**.

### 8.21 2026-09-02 — B34: the GTK3 candidate window

- **Problem:** the GTK3 candidate window was a single-row `GtkLabel` with 10 candidates on one line.
  Qt6 (B33) and Wayland used a vertical list.
- **Fix (`im-hukiime.c`):** the global is now `g_candidate_list` (a vertical `GtkBox`).
  `candidate_window_add_row()` adds one row per candidate ("selkey label + candidate text"). Slot 0
  is `␣` when `space_is_index0` is true. `candidate_window_show(cands[], n, selkeys,
  space_is_index0, cursor…)` clears and rebuilds the list on every call.
- **Also:** the `show_candidates` branch of `handle_response` now collects the raw candidates in a
  `gchar **[10]`. The label logic moved to the view side.
- **Also:** `set_cursor_location` now calls a shared `candidate_window_position()`. Before, `show`
  and `set_cursor_location` each had their own monitor geometry, clamp, and move code.
- **Unchanged:** cursor tracking, monitor clamp, and flip-above when the list does not fit. GTK3
  already followed the cursor; only the layout changed.
- **Test:** `gcc -Wall -Wextra` is clean. `cargo build` and `cargo test` (9+1+2+7+26+2) pass. Before
  a live test you must run `make && sudo install` and update the immodules cache.

### 8.22 2026-09-02 — B35: the tray set the mode back to Chinese and input stopped

Three separate faults were stacked.

- **Problem:** after the tray changed the mode back to Chinese, the typing application did not
  change. Keys went to the virtual keyboard as English.
- **Cause (a):** the mode was per client (the old B20 design). The tray is its own connection.
  Its `SetChineseMode` changed only its own `ClientState`. It never reached the adapter that was
  typing.
- **Cause (b):** after the mode became shared, `set_chinese_mode()` published once on the watch,
  and the answer from `process_message` carried a second `ModeChanged`. The same change went out
  twice as `[ModeChanged, None]`. Each client read "until the first `None`". It treated the first
  copy as its answer and left the second copy in the socket buffer. The next request then read the
  leftover. Every later answer was off by one slot.
- **Cause (c):** the daemon pushes `[ModeChanged, None]` onto the adapter's long-lived connection.
  The Wayland main loop watched only the Wayland `connection_fd` with `libc::poll`. It did not
  watch the daemon socket fd. The pushes stayed unread, so `state.chinese_mode` never updated.
- **Design change:** the Chinese/English mode is now **shared globally** (one IME, one mode, like
  fcitx and ibus). `ServerState` holds `chinese_mode: AtomicBool` and `mode_tx: watch::Sender<bool>`.
  `set_chinese_mode()` publishes only on a real change (the B10 no-op sends nothing). `subscribe_mode()`
  gives each connection a receiver. This **reverses** the per-client mode from B20. The buffer,
  candidates, page, and engine index stay per client.
- **Fix (daemon, `server.rs`):** the `SwitchingManager` struct is gone. `switching.rs` now has the
  pure function `detect_switch(msg, config, current) -> Option<bool>`. `handle_client` uses
  `tokio::select! { biased; _ = mode_rx.changed() => push [ModeChanged]; line =
  timeout(RELOAD_POLL, next_line) => ... }`, so one client's change reaches every connection. The
  line-read branch records `prev_mode` and `carried_mode` before and after `process_message`, and
  after `send_batch` it calls `mode_rx.borrow_and_update()` when the shared mode changed **and** the
  batch already carried a `ModeChanged`. This eats that trigger and stops the second copy (cause b).
  The `Deactivate-FW` path depends on this push, so the code must not eat on every change.
- **Fix (adapter, `hukiime-wayland/src/lib.rs`):** `SocketClient` gained `reader_fd()` (the fd for
  poll), `read_until_sentinel()` (reads exactly one `None`-terminated batch), and `drain_pushes()`
  (a `poll(fd, 0)` gate, one full batch per read, break on an empty batch to avoid a POLLHUP spin).
  `ImeState::apply_response()` holds the shared response match (`ModeChanged` is applied only when
  `chinese != self.chinese_mode`). The main loop now polls the Wayland fd **and** the daemon socket
  fd together (fd = -1 when there is no socket; poll ignores it). When the socket is readable, the
  loop calls `drain_pushes` + `apply_response` **before** the second dispatch.
- **Protocol invariant:** every batch ends with `{"type":"none"}\n`, and `read_until_sentinel` reads
  exactly one batch. Causes (b) and (c) both depend on this rule.
- **Test:** the four `switching.rs` tests use the pure `detect_switch` function. The old
  `b20_mode_is_per_client` test is **replaced** by `b20_mode_is_shared` (client b switches to
  Chinese, client a changes too, and the reverse). `reload_preserves_mode_and_commits_leftover_buffer`
  uses the shared model. ime-core 26 / switching 4 / sidecar 2 / tray 1 / cli all pass. A live test
  after the release install shows the tray changing the mode and the typing side changing at once.
- **Side effect:** the GTK3 and Qt6 adapters also read "until the first `None`", so the double-send
  from (b) was a risk for them too. GTK3 closes the socket on focus_out, and Qt6 changes usually
  start from its own request, so the risk was lower but not zero. The daemon-side fix removes the
  risk for all three adapters. The (c) symptom is visible only on the Wayland adapter.

### 8.23 2026-09-02 — B36: every answer arrived one key late

- **Problem:** each key press got the answer from the **previous** key. A push batch that stood in
  front of the real answer was taken as the answer. The whole protocol stayed off by one slot.
- **Cause:** this is the full fix for cause (b) from B35. B35 stopped the double-send, but the
  structure stayed wrong: a push batch and a reply batch look the same (both `[..., none]`). Any
  active push (the tray, a hot reload, Deactivate-FW) that arrived just before a reply was read as
  that reply. The real reply became the leftover for the next request.
- **Design change:** the protocol adds a **reply marker**. `ServerMessage` gains the `Reply` unit
  variant, serialized as `{"type":"reply"}`. Every server→client send is a **batch** that ends with
  `{"type":"none"}`:
  - a **reply batch** starts with `{"type":"reply"}`, then the payload, then `none`;
  - a **push batch** has no marker; its first line is payload, then `none`.
  A client always reads a whole batch. On a push it applies the batch and **keeps waiting**. It
  stops only on a batch that starts with the marker. A push can never take the place of a reply.
- **Fix (daemon, `server.rs`):** `send_batch(writer, msgs, is_reply)` writes `{"type":"reply"}`
  first when `is_reply` is true, filters `None`/`Reply` out of the payload, and ends with
  `{"type":"none"}`. The four call sites are classified: reload push → false, mode push → false,
  parse error → true, normal reply → true.
- **Fix (Wayland, `lib.rs`):** `read_line` / `read_first_line` / `read_body` / `read_batch` /
  `read_reply`. `send()` calls `read_reply()` and loops until a batch that starts with `Reply`.
  `drain_pushes()` uses `read_batch` (a push starts with payload). `apply_response` gained a
  `Reply` arm.
- **Fix (GTK3, `im-hukiime.c`):** new `read_and_apply_reply()` — batch-aware, checks the first line
  for `reply`, applies pushes, and stops only on a reply. `send_message` calls it.
- **Fix (Qt6, `hukiime_input_context.cpp`):** `readOneBatch(bool *is_reply)` decides `is_reply`
  from the **first complete line**, not from the first `recv()` chunk. This avoids a wrong decision
  when the marker is split across two receives. `sendMessage` loops `readOneBatch` until a reply or
  EOF (guard 8). The dead `socketHasData()` was removed: the old drain-until-empty was not enough,
  because `socketHasData()` returns false while the reply has not arrived, so the next key still
  read the previous leftover. The marker rule blocks until the real reply and fixes the fault at the
  root.
- **Compatibility:** `hukiime-tray` and `hukiime-test` need no change. `Reply` deserializes and does
  not trip the `None` break.
- **Test:** two wire-format tests in `hukiime-socket` (`reply_batch_wires_as_reply_marker_first`,
  `push_batch_wires_without_reply_marker`) use `tokio::io::duplex` pairs and check the byte order of
  marker, payload, and sentinel. The workspace builds and tests pass (hukiime-socket 10). GTK3
  `gcc -Wall -Wextra` and Qt6 `cmake --build` are clean. Deploy needs the GTK3 install, the Qt6 .so
  reinstall, and a service restart.

### 8.24 2026-09-12 — XIM server adapter (X11 / XWayland / Wine)

- [x] New adapter in `crates/xim-immodule/` (C + libxcb-imdkit). It runs **beside** the other
      adapters. The daemon, ime-core, and the existing adapters did not change.
  - [x] M1 proof of concept: XIM registration, input-context lifecycle, event dispatch, commit of
        "hi", pass-through — verified end to end.
  - [x] `im-hukiime-xim.c` v2: routing matches the GTK3 `filter_keypress`; the B36 socket protocol
        (reply marker + push/None batch boundaries); Shift-tap NUL sentinel; Ctrl+Space toggle;
        Ctrl/Alt combos pass through. The candidate window and PgUp/PgDn paging came later, on
        2026-09-16.
  - [x] The imdkit sync protocol is fully confirmed: the client side answers every `SYNCHRONOUS`
        message with `sync_reply` (three auto-ack sites in `clientprotocolhandler.c`). The IM side
        uses `use_sync_mode=true` and `use_sync_event=false`. `client->sync` is set only during an
        IM→client pass-through forward. There is no deadlock risk; pumping X events is enough.
  - [x] `test_xim_client.c`: a programmatic E2E test client (no xdotool, no GUI). Five scenarios:
        S1 Ctrl+C → forward; S2 Shift tap → press forward + release NUL; S3 `h` → commit/preedit;
        S4 Ctrl+Space → consumed; S5 `h` → the complementary path. It uses the `imdkit` client
        library (`-lxcb-imdkit`) and `xcb_create_nested_list` to build the input context and set IC
        focus. It pumps `xcb_poll_for_event` + `xcb_xim_filter_event` so the auto-ack flows back.
  - [x] The Makefile gained a `test_xim_client` target and `all` (`make` builds both binaries).
  - [x] **E2E passed** (2026-09-12): S1 forward, S2 press forward + release consumed, S3 preedit,
        S4 consumed (the daemon flushed the composing buffer as a Commit), S5 commit `h`. Both
        paths (Chinese preedit / English commit) work.
    - **Three client-side gotchas:** (1) `xcb_xim_open` is asynchronous. The three reply steps
      (OPEN → ENCODING → EXTENSION) must advance through the local pump `xcb_poll_for_event` +
      `xcb_xim_filter_event` to move imdkit's `open_state` to `XIM_OPEN_DONE`; the create_ic retry
      loop pumps one round and retries, and `sent == false` must **not** break the loop. (2) The
      reply callback of `xcb_xim_create_ic` must not be NULL — when imdkit gets a CREATE_IC_REPLY
      with `callback.create_ic == NULL` it never notifies the client, so `g_ic` is never set.
      (3) The daemon flushes the composing buffer into a `Commit` on `SetChineseMode`
      (server.rs:461-463). Before S4's Ctrl+Space, S3 leaves a preedit, so the client receives
      `R_COMMIT` instead of `R_NONE`; the S4 assertion accepts `R_COMMIT` as valid.
  - [x] **CJK mojibake fix** (2026-09-12): an XIM commit is a byte-level protocol.
        `xcb_im_commit_string` (imdkit) does not transcode. X11 clients (xterm, Wine) default to
        COMPOUND_TEXT, so raw UTF-8 bytes were decoded as single-byte characters and every CJK
        character was wrong. Fix: the adapter advertises `{UTF8_STRING, COMPOUND_TEXT}`, records the
        client's chosen encoding from `XCB_XIM_ENCODING_NEGOTIATION` (`g_chosen_im_enc`), and
        `wire_encode()` converts each commit/preedit before sending (UTF-8 goes as-is; CT goes
        through `xcb_utf8_to_compound_text`; an XLC failure falls back to raw UTF-8). `main()` calls
        `xcb_compound_text_init()`. GTK3, Qt6, and Wayland use UTF-8 everywhere and never had this
        bug (it is XIM-only). Verified with xterm: CJK is correct.
  - [x] **Editing keys (BS/Space/Del/Tab) routing investigation** (2026-09-12): the report said
        "after typing Chinese, BS/Space/Del/Tab delete random text". The server log shows all these
        keys go through `forward()` back to the app (`composing=false`, the character is already
        committed). They do not go to the daemon. This is correct: after a commit, editing is the
        app's job (BS deletes back, Space inserts a space, Del deletes forward, Tab inserts a tab).
        hukiime does not intervene. **Next-day conclusion:** the user confirmed "the app editing
        normally is enough" — forwarding to the app is correct, and no whole-character
        backspace-recompose is needed.
  - [x] **Editing-key idle-forward E2E verification** (2026-09-13): `test_xim_client.c` gained
        `editing_key_scenarios()`. It presses ESC first (daemon `key == '\x1b'` → `engine.reset()`
        → `Reset`, which clears composing), then checks BS(22) / Space(65) / Del(119) / Tab(23).
        Each key asserts press + release = 1 forward each = 2 forwards total. All four keys pass.
        Gotcha: the BS press once measured "only 1" when it ran right after S5 (which leaves
        composing = `h`). That is a **test-ordering** effect, not an adapter bug: with
        composing = true, BS goes to the daemon by design to clear composing. The ESC reset makes
        all four keys normal. `setvbuf(stdout, _IOLBF)` was added because fully-buffered stdout made
        stderr (the forward count) print before stdout (the scenario titles).
  - [x] **Candidate window** (2026-09-16): `show_candidates` no longer only writes a log line. It
        draws its own `override_redirect` popup (cairo over a separate `g_xdisp` Xlib connection)
        anchored at the X pointer (`XQueryPointer`). The IM draws the list from the daemon's page
        slice. The client (imdkit) never receives a candidates callback, so selection stays on the
        physical selkeys. E2E: `=` → preedit, `a` → `[ａ Ａ]` window `60x56` at the pointer, **Space
        slot 0 → the daemon commits `utf8[efbc81]` = `ａ` U+FF41**; `xwininfo` confirms the 60x56
        window. Screenshots were blocked by `X_GetImage` `BadMatch` on the `:1` server (`import`,
        `xwd`), so the committed character was verified from the server log's pre-CT UTF-8 hexdump.
  - [x] **CT-through commit note**: imdkit's `_xcb_xim_handle_commit` passes the wire bytes to the
        callback without transcoding, so against COMPOUND_TEXT the client's `committed_string` is
        CT-escaped, not raw UTF-8. Tests assert the routing (R_COMMIT) on the client and the exact
        character on the server log's hexdump.
  - [x] **PgUp/PgDn paging** (2026-09-16): `route_press` sends `page_up` / `page_down` for XK
        112/117 (im-hukiime-xim.c:597). E2E `paging_scenario()`: `x` (11 candidates) page 0 `n=10`
        `'水'` → PgDn page 1 `n=1` `'㐅'` → PgUp page 0 `n=10` (server log). The adapter consumes the
        paging keys (the client sees `R_NONE`).
  - [x] **im-config + systemd install** (2026-09-20): `im-hukiime-xim` → `/usr/local/bin/`;
        `25_hukiime-xim.{conf,x11_env,x11_launch}` → `/usr/share/im-config/data/`;
        `hukiime-xim.service` → `~/.config/systemd/user/` and enabled (starts at login).
        `im-config -l/-n` does not run inside a Wayland session (by design), so XIM routing on this
        host comes from the Hyprland `env.lua`. Its `XMODIFIERS` name mismatch was fixed: it said
        `@im=hukiime`, but the server registers as `hukiime-xim` (im-hukiime-xim.c:795); it now says
        `@im=hukiime-xim`.
  - [x] **Wine live test** (2026-09-20): `wine notepad.exe` under XWayland `:1` with
        `XMODIFIERS=@im=hukiime-xim` types Chinese through the XIM server. Keys were injected with
        `xdotool key`. The full Wine end-to-end path is confirmed.
  - Technical plan: `docs/xim-impl-plan.md` (M1 function mapping + risks R1–R10). Decisions: follow
    the fcitx5 5.1.21 `src/frontend/xim/` blueprint; **do not** use gcin's private wire; the XIM side
    drops solo-Shift (the push model cannot receive the release event); only Ctrl+Space switching is
    supported.

### 8.25 2026-09-16 — B37: the tray shows a red "?" for one frame at boot

- **Problem:** at boot, the tray icon first shows the red "?" (disconnected) icon, then changes to
  中/EN about 250 ms later.
- **Cause:** two facts combine. (1) The tray host (waybar) asks for `icon_pixmap` the moment the SNI
  item registers. At that moment `hukiime-tray`'s shared state is still the initial
  `connected: false`, so the **first visible frame is always** the red "?" (the only place that
  glyph is drawn: `render_text_icon(false, false)`). (2) The daemon socket does not exist until
  `load_slots()` finishes parsing the `.cin`/`.toml` tables. `Type=simple` only guarantees the
  process started, not that the socket was bound.
- **Fix 1 (tray, `crates/hukiime-tray/src/main.rs`):** `main()` now runs a bounded retry loop
  (`query_status()`, 8 × 250 ms) **before** it registers with the SNI watcher. It reads the daemon's
  real state first, so the first icon waybar fetches already shows 中/EN. If the daemon is really
  down, the "?" stays (the intended "not connected" warning) and the poll loop still recovers later.
  A `disconnected_state()` helper is now shared by the initial value and the poll-failure path.
- **Fix 3 (daemon, `hukiime-socket/src/server.rs` + `hukiimed.rs`):** `ServerState::new_empty()`
  starts with **no engine bank** but a live socket. `hukiimed` `main()` now runs: `new_empty()` →
  `early_bind()` (unix `UnixListener` / windows `TcpListener`) binds the socket **the instant the
  daemon starts** → `tokio::task::spawn_blocking(load_slots)` → `install()`. A client that connects
  during the short parse waits on the listener and gets a benign reply instead of `ECONNREFUSED`.
  The Wayland adapter sends again on the next focus, and the tray re-polls, so the state heals by
  itself when `install()` lands the bank (< 1 s). `spawn_blocking` is **required**: `#[tokio::main]`
  is current-thread, so a blocking parse on the async task would stop the runtime and the socket
  would never come up first.
- **Safety during the bind-then-load window:** `run_server()` (both `cfg` variants) now takes the
  **pre-bound listener** instead of binding its own. `process_message()` has an **empty-bank guard**
  at the top: `if state.slots.is_empty() { return vec![ServerMessage::None]; }`. This covers *any*
  message (including `GetStatus`, which would otherwise index `slots[cur]` and panic) with no
  desync. The normal reply path (`send_batch(..., is_reply = true)`) still wraps it as
  `{"type":"reply"}` + `{"type":"none"}`, so the B36 batch rule holds.
- **Verified:** `cargo build --workspace` + `cargo test --workspace` pass (ime-core 26,
  hukiime-socket 10, tray 1, sidecar 2, cli 9). The release build was installed to `/usr/bin/` and
  `hukiimed` + `hukiime-tray` were restarted. The first boot frame now shows the correct 中/EN.
- **Files:** `crates/hukiime-socket/src/server.rs` (new_empty, run_server, process_message guard);
  `crates/hukiime-cli/src/bin/hukiimed.rs` (main + early_bind); `crates/hukiime-tray/src/main.rs`
  (pre-registration query + disconnected_state).

**Number note:** the macOS branch used **B37** for a different bug (the macOS page>0 selection
fault, see 8.29). The two B37 entries are unrelated.

### 8.26 2026-10-04 — B38 to B42: adapter and daemon robustness

- [x] **B38** (GTK3): `ctx->composing` stayed TRUE after the first commit, so Enter, Del,
      BackSpace, and ESC were taken away from the app. `ctx->composing` was only updated in the
      `preedit` branch of `handle_response`. The `commit` and `reset` branches cleared the preedit
      but never the flag, so the idle-forward gate `!(chinese_mode && composing)`
      (im-hukiime.c:699) never opened again after the first commit in Chinese mode. Fix: set
      `ctx->composing = FALSE` in both the `commit` and `reset` branches (Qt6 and XIM already set
      the flag correctly). `gcc -Wall -Wextra` is clean.
- [x] **B39** (Qt6): `handleResponse` had dead duplicate `else if` branches. `config` appeared
      twice — the first one was an **empty** body that hid the real parser, so the daemon `Config`
      with selkeys/space_is_index0 was silently ignored after an engine switch or hot reload.
      `reset`/`commit` also appeared twice, so the `hideCandidates()` copies were unreachable and a
      Reset left an old candidate window on screen. Fix: removed the empty `config` branch so the
      real parser is reachable, added `hideCandidates()` to the live `reset` branch, and deleted the
      dead duplicates. `cmake --build` is clean.
- [x] **B40** (GTK3 + XIM): a raw `write()` to a dead daemon socket raises SIGPIPE and **kills the
      host application** (the IM module lives inside the app process) or the XIM server, the first
      time it writes after a daemon restart. The existing reconnect/retry paths never ran. Fix:
      `write()` → `send(..., MSG_NOSIGNAL)` at all 3 sites (GTK3 `send_message` ×2, XIM `ctx_send`
      ×1). The call returns EPIPE and reconnect works. Per-send `MSG_NOSIGNAL` was chosen over
      process-wide `signal(SIGPIPE, SIG_IGN)`: an IM module must not change the host application's
      global signal setup. gcc/cmake clean.
- [x] **B41** (Qt6): `sendMessage` still used raw `::write()` on the daemon socket — the same
      SIGPIPE kill as B40, missed in the B40 sweep. Fix: `::send(..., MSG_NOSIGNAL)` (`readOneBatch`
      uses `::read` and was not affected). `cmake --build` is clean.
- [x] **B42** (daemon): `ClientState::reload()` panicked on `self.slots[self.current]` when a client
      had connected during the B37 bind-then-load window (its live slots were empty because the bank
      was empty at connect time) and `install()` later landed the bank. The first reload panicked
      and the connection was dropped, which defeated B37's "queue on the listener, get a benign
      reply" design. Fix: build `commit_text` with `self.slots.get(self.current)` — empty slots
      simply have no buffer to carry over, then the normal rebuild proceeds. New regression test
      `reload_from_empty_client_slots_does_not_panic`; hukiime-socket 11/11 pass.
- **Files:** `crates/gtk-immodule/im-hukiime.c` (B38 flag ×2, B40 send ×2);
  `crates/qt-immodule/hukiime_input_context.cpp` (B39 branch chain, B41 send ×1);
  `crates/xim-immodule/im-hukiime-xim.c` (B40 send ×1); `crates/hukiime-socket/src/server.rs`
  (B42 reload guard + test).
- **Deploy:** `hukiime_lib_deploy` (build + install + immodules cache) + `hukiime_deploy` (daemon
  release + restart) + `systemctl --user restart hukiime-xim`. GTK/Qt applications must be
  restarted to load the new .so.

### 8.27 2026-10-06 — graceful SIGTERM in the Wayland adapter (Known Issue #2 closed)

- **Problem:** restarting `hukiime-wayland` while keys were physically held made the Wayland
  compositor replay the buffered key events to the terminal (a flood of characters).
- **Fix:** the adapter now handles SIGTERM/SIGINT gracefully. An async-signal-safe handler writes
  to a self-pipe that wakes the main loop. The loop keeps the keyboard grab active and waits
  (at most 3 s) for every physically held key (`keys_down`) to be released, then releases the grab
  and exits. With no keys held it exits at once. `ExecStopPost=/bin/sleep 0.5` was removed from the
  service file. SIGKILL or a crash still replays (unavoidable).

### 8.28 2026-10-08 — B22: ime-core unit tests

- [x] ime-core now has 47 unit tests: the B4/B24/B25/B26/B29/B30 regressions plus full
      state-machine coverage (Idle/Composing/Ambiguous/CandidateOpen control keys, space semantics
      with and without `space_is_index0`, implicit selection `CommitAndCompose`, the NUL sentinel in
      all 4 states, `clone_box` independence, preedit key-name formatting).
- [x] Also: the Qt6 production `qDebug` diagnostics were removed (B32 note), and the ime-core clippy
      `collapsible_if` warning was fixed.

### 8.29 macOS IMKit adapter (merged into `master` 2026-10-14)

This work was done on branch `macos-imkit`. The branch merged into `master` on 2026-10-14, so the
macOS code now shares one tree with the XIM adapter, the B37 tray fix, B38–B42, the SIGTERM fix,
and KI-6. The engine code is the same (only a clippy refactor in `handle_candidate_open` plus
added tests), so all engine rules in this file apply to macOS too.

- [x] `crates/hukiime-macos/` — a Rust cdylib that puts `TableEngine` behind a C ABI. `crates/
      hukiime-macos/hukiime_macos.h` declares **13 exports**: `hukiime_create`/`hukiime_destroy`,
      `process_key`, `get_preedit`, `get_candidates`, `get_selkeys`, `can_extend`,
      `space_is_index0`, `get_ime_name`, `reset`, `free_string`, and the two engines.toml helpers
      (`load_engines_json`/`save_engines_json`). The zh/en mode lives on the Swift side (per
      `IMKInputController`), not in the FFI. One FFI call in, one JSON value out. There
      is no daemon, no socket, and no batch protocol (same bypass pattern as Android).
- [x] `macos/Sources/` — 7 Swift files, about 840 lines, an `IMKInputController` (IMKit) adapter.
  - Key routing follows the GTK3/XIM ladder: Chinese mode + root key/selkey → engine; editing keys
    while not composing → pass through; Shift tap via `flagsChanged` (no timer needed on macOS);
    Ctrl+Space and Ctrl+Shift change mode / cycle engines.
  - The candidate window is the system `IMKCandidates`. It is fed **only the current page**, with an
    `isChangingPage` guard so the list is not rebuilt while the user pages. PgUp is keycode 116 and
    PgDn is 121 (macOS virtual key codes, not evdev).
  - Page>0 selection: `abs = currentPage * 10 + (spaceIsIndex0 ? rel + 1 : rel)`.
  - **B37\*** (this branch's B37): at page > 0 a selkey always committed a candidate and could never
    extend the buffer. Fixed with the same `!canExtend` guard as Android B26/B27.
  - A menu-bar `NSStatusItem` shows 中/EN and toggles the mode. Note: `chineseMode` is
    per-`IMKInputController` (per app), so the menu-bar icon can disagree with the focused app.
    (This was superseded by B43 on 2026-10-21, see 8.31: the icon is now static and the second
    `NSStatusItem` is gone.)
  - Engine configuration comes from `~/Library/Application Support/Hukiime/engines.toml`, read
    through the FFI `rebuild`/load helpers.
- [x] Build and install: `make -C macos bundle` builds the .app (`com.hukiime.inputmethod.dayi`,
      display name 虎崎輸入法, minimum macOS 14.0), copies it to `~/Library/Input Methods/`, and
      registers it. `make -C macos log` tails the IMK debug log.

### 8.30 2026-10-14 — KI-6: the tray engine switch did not reach the typing app

- **Problem:** with 2 or more engines, a tray right-click (`NextEngine`) changed only the tray's
  own engine index. The application that was typing stayed on the old engine (Known Issue 6).
- **Cause:** `NextEngine` changed the per-client `current` index of the connection that sent it.
  The zh/en mode is shared globally (B35), but the engine index was not.
- **Fix (daemon, `hukiime-socket/src/server.rs`):** the engine index is now **shared globally**,
  like the mode. `ServerState` holds `engine_index: AtomicUsize` + `engine_tx:
  watch::Sender<usize>`. `set_engine_index()` publishes only on a real change (the B10 no-op rule).
  `NextEngine` advances the shared index; every other connection picks it up through a third
  `tokio::select!` branch (`engine_rx`) and pushes `Commit` (its own leftover buffer, per-client
  B20) + `EngineChanged` + `Config` — the same shape as the hot-reload push. `ClientState.current`
  is now a mirror, synced at connect, on `reload()`, and on the watch push. `install()` clamps the
  shared index when the bank shrinks. The B35 sender-side double-send guard now covers the engine
  watch too (`carried_engine` → `borrow_and_update()`). This **reverses** the per-client engine
  index from B20/8.22; the buffer, candidates, and page stay per client.
- **Adapters:** no change. The Wayland adapter already applies `EngineChanged`/`Config` pushes;
  GTK3, Qt6, and XIM apply `Config` (selkeys + `space_is_index0`) and skip `EngineChanged`.
- **Test:** 3 new `server.rs` tests (shared index across clients, leftover-buffer commit on the
  switch push, `install()` clamp); hukiime-socket 14/14. A live isolated-daemon test (2 engines,
  2 connections): the tray switched A → B, the typing client received exactly one
  `[EngineChanged, Config]` push, then its `a` key committed the B engine's character; the reverse
  direction (app → tray push), the no-op case (index unchanged → no engine push), and the
  last-engine → EN reset (index 1 → 0 → both pushes) also pass, with no protocol desync.

### 8.31 2026-10-21 — B43: one static macOS icon + the IMK menu (merged from `macos-imkit`)

This work was done on branch `macos-imkit` on 2026-09-06 as "B39". The branch commit was never
pushed before the 10-14 merge, so it entered `master` with this second merge. On the branch the
id collided with master's B39 (Qt6 dead branches), so the docs renamed it **B43**.

- **Problem (macOS):** two menu-bar icons — the IMK icon plus a second `NSStatusItem` that
  changed picture with the 中/En mode; the Setup window listed no engines; two engine config
  formats lived side by side.
- **Causes:** (a) the old `MenuBarController` code path (a second `NSStatusItem`); (b)
  `ComponentInputModeDict` in `Info.plist` exposed two TIS modes (`.chinese`/`.english`);
  (c) engines were stored in the legacy `table.cin` + `config.toml`, but Setup and
  `EngineManager` read only `engines.toml`.
- **Fix (Swift):** removed `MenuBarController` and the `AppDelegate` status-item code. The
  中/En mode is now a plain internal `chineseMode` flag (Shift tap / Ctrl+Space / IMK menu).
  `HukiimeInputController` gained a `menu()` override: mode toggle + engine list
  (`EngineManager.slots` + `selectIndex(_:)`) + "Open Setup…".
- **Fix (bundle):** `Info.plist` sets `tsInputMethodIconFileKey = dayi3.tiff` and
  `CFBundleIconFile = dayi3`, no `ComponentInputModeDict`. `Makefile` gained an `icns` target
  (`icons/dayi3.png` → `iconutil -c icns`); `bundle` depends on it.
- **Fix (config):** `~/Library/Application Support/Hukiime/engines.toml` (`[[engine]]` entries)
  is the one path for Setup and `EngineManager.load()`; the legacy `table.cin`/`config.toml`
  fallback is kept for old installs.
- **Platform note:** macOS now matches vChewing/OpenVanilla convention — static icon, the mode
  does not change the picture, the IMK menu owns mode/engine/Setup. Linux/Windows/Android keep
  their own icon-switch convention.
- **Interaction with KI-6:** the IMK menu switches engines through the in-process FFI
  (`selectIndex`), not through the daemon, so the KI-6 shared daemon index does not apply to
  macOS. Live check on the Mac is still to do.

---

### 8.32 2026-11-30 — B44: property test suite, the Composing mode-key fault, and O(1) `clone_box`

- [x] **Property-based invariants** added to ime-core: `crates/ime-core/src/properties.rs`
  (dev-dependency `proptest`, 512 cases per property, random key sequences up to length 64 over
  the real dayi3 table, shrinking on, failing seeds recorded in
  `crates/ime-core/proptest-regressions/properties.txt`). Each property pins a historical bug
  class:

  | Property | Bug class it pins |
  |---|---|
  | `nul_never_enters_buffer` | B8 |
  | `extend_beats_selection` | B4/B24/B25/B26/B27 (meta-invariant: `can_extend(key)` and non-Idle ⇒ the key extends the buffer; the only legal commit is `auto_commit_single` of the newly completed entry) |
  | `mode_key_never_swallowed` | B29/B30 (after the mode key the buffer must end with the mode key; Composing is excluded since the B44 revert) |
  | `state_matches_buffer` | the invariant B38 breaks at the adapter mirror (buffer non-empty ⇔ state ≠ Idle) |
  | `candidates_match_trie` | B2/B3 (shown candidates always equal `trie.get(buffer)`) |
  | `enter_commits_raw_buffer` | the Enter raw-commit contract |
  | `esc_always_clears` | the ESC edge in all four states |
  | `clone_is_independent` | B20 |

- [x] **B44** (found by `mode_key_never_swallowed`; shrunk minimal input: seq `\ . 4 /` then `=`):
  - **Problem:** in the Composing state (a prefix with no candidates yet, e.g. `m4`), pressing
    the mode key `=` returned `Reset` and lost the `=`. `=X` extended words were not typable
    from such a prefix. This is the B29 variant the B29 fix missed — B29 added its branch to
    `handle_ambiguous` only.
  - **Cause:** `handle_composing` pushed `=` onto the buffer; `m4=` is not a valid entry, so
    `evaluate()` hit `(true, false)` → `do_reset()`.
  - **Fix (ime-core):** added the mode-key branch to `handle_composing` (after space, before
    the selkey branch): `is_mode_key && !can_extend` → discard the dead prefix (`reset_silent`),
    push the mode key, `Composing`, `evaluate`. Composing has no candidates to implicit-select
    (unlike the B29 Ambiguous case), so a plain restart is correct.
  - **Test:** the property now passes; regression test `test_composing_mode_key_restarts_not_swallowed`;
    the proptest regression file replays the found seed forever. ime-core 56/56 (47 unit + 8
    property + 1 regression). The whole workspace builds and passes.
  - **REVERTED the same day (user decision):** the user ruled that `=` is a plain
    **root key**, so it must follow the dead-buffer key rules: a dead prefix + mode key
    (`m4` + `=`) **Reset**s — buffer and key discarded, nothing committed, no restart on
    `=`. The `handle_composing` mode-key branch was removed; the regression test became
    `test_composing_dead_prefix_mode_key_resets` (it pins the Reset). The `handle_ambiguous`
    mode-key branch from B29 is **kept** (`x` + `=` still implicit-selects and restarts on
    `=` — the candidate window is already open there, parity with CandidateOpen).
    `mode_key_never_swallowed` no longer covers Composing (`prop_assume`); the mode key is
    pinned in CandidateOpen by `dead_root_key_matrix`. See 8.33.
- [x] **Performance — O(1) `clone_box` (the only measured 10× win).** Benchmarked the hot path
  (`crates/ime-core/examples/bench.rs`): `process_key` 85 ns/key, .cin parse + trie build 3 ms
  (28,001 entries), `preedit()` 11 ns — none of these is the bottleneck. But `clone_box` cost
  **1,092 µs per connection**: every socket connection deep-copies the whole trie (GTK3 opens a
  connection per focus in/out), and every hot reload rebuilds each client's engine. Fix:
  `TableEngine` stores `Arc<CinTable>` + `Arc<SidecarConfig>`; `clone_box` shares both with
  `Arc::clone`. Measured **0.0 µs** (>1000×). No public API change, no adapter change.
- **Files:** `crates/ime-core/src/lib.rs` (B44 branch, Arc fields, `clone_box`, regression test);
  `crates/ime-core/src/properties.rs` (new); `crates/ime-core/Cargo.toml` (proptest);
  `crates/ime-core/examples/bench.rs` (new); `crates/ime-core/proptest-regressions/properties.txt` (new).

---

### 8.33 2026-11-30 — B45: stale candidates in the Composing state, and the dead-buffer matrix

**B45 — the engine kept the previous buffer's candidate list in Composing**

- **Problem:** the public `candidates()` view did not match the buffer in the
  Composing state. `m` (Ambiguous, 6 candidates) + `4` (`m4` is a valid longer
  prefix with no entry of its own) left buffer `m4` still carrying `m`'s 6
  candidates.
- **Downstream damage (Android):** `HukiimeIME.kt` decides selkey interception
  from `eng.candidates()`, which is page-independent. With the stale list,
  `m4` + `'` committed 冂 (`m`'s 2nd candidate) while the desktop swallowed
  the same key. The engine never saw the key.
- **Downstream damage (daemon, latent B3-class):** the `UpdatePreedit` arm of
  `process_message` did not clear `all_candidates`/`candidate_page`. After
  paging, a Composing transition left a paged stale list, so the page>0
  selkey interception committed a character of the shorter buffer. With
  dayi3.cin (no code > 3 keys) the fault is unreachable; a table with >10
  candidates and 4-key extensions makes it reachable.
- **Fix (ime-core):** the `(true, true)` arm of `evaluate()` (valid prefix, no
  entry → Composing) now clears `self.candidates`. The invariant "the public
  `candidates()` view matches the current buffer in every state" is pinned by
  the tightened `candidates_match_trie` property (the Ambiguous/CandidateOpen
  guard was removed; it found a second stale path, seq `\ . 4 /`).
- **Fix (daemon):** the `UpdatePreedit` arm now clears `all_candidates` and
  sets `candidate_page = 0`.
- **Fix (adapters — window hiding):** Wayland and XIM already hid the
  candidate window on every `preedit` message. GTK3 and Qt6 did not, so they
  now call `candidate_window_hide()` / `hideCandidates()` in the `preedit`
  branch (parity). A `show_candidates` later in the same batch re-shows it.
- **Test:** 3 new unit tests (`test_composing_clears_stale_candidates`,
  `test_composing_selkey_keeps_buffer_never_stale_commit`,
  `test_dead_root_key_matrix_in_composing_resets`); 1 new daemon test
  (`update_preedit_clears_stale_page_candidates` — 12 candidates, paged, then
  a Composing transition must drop the list). ime-core 60/60, hukiime-socket
  15/15, workspace green. No Kotlin change: the engine fix makes the Android
  intercept condition `candidates.isNotEmpty()` correct on its own. Android
  needs `./gradlew buildRustLibs` to pick up the engine fix.

**Dead-buffer matrix (documented decision — keep as is, do not unify)**

A key that is neither extendable (`can_extend`) nor a valid selection has no
good outcome: every IME must choose what to destroy. The verified behavior:

| Buffer state | dead table root key | dead selkey |
|---|---|---|
| Composing (`m4`) | **Reset** — buffer lost, key lost | swallow, buffer kept (B4) |
| Ambiguous (`x`, `==`) | **Reset** — buffer lost, key lost | swallow, buffer kept (B25) |
| CandidateOpen (`40`, `d5`, `k1` — a complete entry) | **implicit-select cand[0] + restart** with the key | (selkeys select) |

- The Composing/Ambiguous Reset and the CandidateOpen implicit-select are the
  two designed branches, not an inconsistency to remove. CandidateOpen means
  the composition is already a valid complete entry, so saving its first
  candidate is right. Composing/Ambiguous are not completable, so implicit
  commit would output a character the user never finished.
- **Mode key `=` (user decision, 2026-11-30):** in **Composing** the mode key
  follows the matrix exactly like a dead table root key — dead prefix + `=`
  (`m4` + `=`) → **Reset**, nothing committed (B44 reverted, see 8.32). In
  **Ambiguous** the B29 branch is kept as the documented exception: the
  candidate window is already open there, so `x` + `=` implicit-selects the
  first candidate and restarts on `=` — parity with CandidateOpen, where the
  shared root/mode-key branch does the same.
- External comparison (sources checked on disk):
  - **gcin 2.9.4** — `gtab-invalid-key-in` = 1 default: an invalid key during
    composition is **swallowed, buffer kept** (`invalid_key_in()` gtab.cpp,
    plus the MaxPress bell path). gcin's implicit select
    (`gtab-press-full-auto-send`) fires only at the **MaxPress complete-code
    boundary**, not on wrong keys.
  - **DIME** — `ClearOnBeep` = TRUE default: an invalid key **clears the whole
    composition** (KeyProcesser.cpp / Config.cpp).
  - **PIME** — blind append: `compositionChar +=` with `maxCharLength` = 4
    (cinbase); the invalid key enters the buffer.
  - **Official Dayi 8.0 (Windows)** — the user-selectable 組字錯誤 modes;
    "自動清除模式" clears on a composition error (manual lines 110, 1496).
- Our rule = the narrow "auto-clear" family (same as Dayi 8.0's option and
  DIME's default) in Composing/Ambiguous, plus the gcin full-code implicit
  select in CandidateOpen. No external IME implicit-commits a dead root key in
  a dead (incomplete) buffer, so the matrix is **kept, not unified**.
- New property `dead_root_key_matrix` pins the decision: a dead root key in
  Composing/Ambiguous must `Reset` (never implicit-commit); in CandidateOpen
  it must `CommitAndCompose`. Any future change must be a deliberate edit of
  this property.

**Files:** `crates/ime-core/src/lib.rs` (B45 clear + 3 regression tests);
`crates/ime-core/src/properties.rs` (tightened `candidates_match_trie`, new
`dead_root_key_matrix`); `crates/hukiime-socket/src/server.rs` (UpdatePreedit
arm + new test); `crates/gtk-immodule/im-hukiime.c` + `crates/qt-immodule/hukiime_input_context.cpp`
(preedit hides the candidate window).

---

### 8.34 2026-12-02 — B46: `drain_pushes` left a queued push batch in the BufReader buffer

Found by the new test-coverage batch (55 tests added to the five Rust crates that had
none: `hukiime-macos` 17, `hukiime-wayland` 15, `hukiimed` 8, `hukiime-ctl` 5,
`hukiime-tray` 10; workspace total 144, all green). The Wayland tests drive
`SocketClient` over a `UnixStream::pair()` fake daemon.

- **Problem:** the Wayland adapter delayed a daemon push. When the daemon sent two
  push batches close together (for example a mode change, then a hot-reload push),
  the adapter applied the first and did not see the second until some Wayland event
  woke the main loop. The adapter's mode/engine state stayed stale in the window.
- **Cause:** the `SocketClient::drain_pushes()` gate polled only the daemon socket fd.
  The kernel can deliver both batches in one `read()`. After the adapter consumes
  the first batch, the second batch's bytes sit in `BufReader`'s user-space buffer,
  so `poll(fd, 0)` reports no POLLIN and the drain loop exits. This is the
  B35/B36 push-handling family.
- **Fix (`hukiime-wayland/src/lib.rs`):** gate on the reader buffer first —
  `let buffered = !self.reader.buffer().is_empty();` — skip the poll when bytes are
  already buffered, and poll the fd only when the buffer is empty.
- **Test:** two regression tests pin the behavior:
  `drain_pushes_returns_empty_without_pending_data` and
  `drain_pushes_reads_queued_push_batches_then_stops` (both batches in one write;
  the drain must consume both, then stop). `cargo test -p hukiime-wayland` 15/15;
  the new test code adds no clippy warnings. Unit-level verification only — the
  live desktop fix needs a release build + install + `systemctl --user restart
  hukiime-wayland`.

---

### 8.35 2026-12-02 — B47–B51: the C/C++ adapter test batch (XIM, GTK3, Qt6)

Added unit suites to the three Linux adapters that had none. Each suite includes the
production source into one test TU, so file-static helpers and private state are
reachable with no daemon and no display. Found and fixed five real bugs.

- [x] **Test harnesses** (all three run offline):
  - `crates/xim-immodule/test_xim_unit.c` — 20 tests. Trick: `#define main
    xim_main_unused` before `#include "im-hukiime-xim.c"`. Makefile targets
    `test_xim_unit` + `test`.
  - `crates/gtk-immodule/test_gtk_unit.c` — 18 tests. Trick: register the module
    type with `hukiime_im_context_register_type()` + `g_type_module_use()` (the
    GTypeModule subclass must wire `load`/`unload` or `g_type_module_use` crashes
    at NULL). Fake daemon over `socketpair`; the poll gate watches `ctx->sockfd`,
    not the peer. Makefile target `test`.
  - `crates/qt-immodule/test_qt_unit.cpp` — 23 tests (QtTest, `ctest`). Trick:
    `#define private public` before the header, then include the plugin .cpp in
    the same TU (the plugin .so is NOT linked, so no duplicate symbols); the
    header is listed in the test target so AUTOMOC generates the class moc.
    `QT_QPA_PLATFORM=offscreen` (set as a CTest property) makes the QWidget
    candidate window testable. moc gotcha: moc cannot lex a raw string literal
    (`R"(...)"`) that contains a backslash — a class holding one makes moc emit
    an EMPTY `.moc` ("No relevant classes found") and the link fails on the
    vtable. Plain escaped C strings only.
  - Covered per adapter: batch reader boundaries (reply marker vs push, marker
    split across reads, EOF mid-batch), `handleResponse` state mirrors (B38
    composing flag, config selkeys, candidate window show/hide), key routing
    (Ctrl+Space, Ctrl/Alt combos, shift-tap NUL sentinel + combo cancel, idle
    editing-key gate, PgUp/PgDn), socket-path resolution, sendMessage wiring.
- [x] **B47** (XIM): `read_line` at EOF mid-line returned the byte count without
  NUL-terminating the buffer, so the caller parsed stale stack bytes. Fix:
  NUL-terminate on EOF. Pinned by a unit test.
- [x] **B48** (XIM): the `config` parser **dropped the `]` selkey**. Inside a
  quoted element the scan also stopped at `,` and `]`, but `]` is a legal Dayi
  selkey CHAR: the element `"]"` ended the array scan early and every later key
  was lost. Fix: inside a quoted element only `"` ends it. Parity check: the
  GTK3 and Qt6 parsers never had this bug (verified by tests in all three).
- [x] **B49** (GTK3): `json_append_unescaped` decoded `\uXXXX` but not the other
  JSON escapes (`\"`, `\\`, `\n`, `\t`, `\r`). serde_json escapes `"` and `\` in
  every text value, so preedit/commit text carrying the `'`/`"`/`\` selkeys
  gained stray backslashes or truncated at an escaped quote. Fix: decode the
  standard escapes (parity with the XIM `json_extract_str`).
- [x] **B50** (Qt6): the same escape family — `handleResponse` extracted commit
  and preedit text by scanning to the next **raw** quote (truncation at `\"`) and
  left doubled backslashes. Fix: new `json_extract_str` helper (parity with
  B49/XIM) applied to commit, preedit, and candidate values.
- [x] **B51** (Qt6): `readOneBatch` discarded every byte a single `read()`
  delivered AFTER the `none` sentinel line. When the daemon coalesced a push and
  the reply into one chunk, the reply folded into the push batch, was applied as
  a push, and `sendMessage` then waited forever for a reply that had already
  arrived (the B46 coalescing class on the Qt side — the test run hung before
  the fix). Fix: carry the tail bytes in `m_batch_carry` for the next
  `readOneBatch`; the sentinel is now judged line-complete (`none` + `\n`).
- **Characterized, not changed:** GTK3/XIM `get_socket_path` hardcode
  `/run/user/<uid>/hukiime.sock`; Qt6 `socketPath()` honors `XDG_RUNTIME_DIR`.
  None of the three reads `HUKIIME_SOCKET` (only the daemon does).
- **Test totals:** XIM 20, GTK3 18, Qt6 23 — all green
  (`make test` in each C dir, `ctest --test-dir build` in Qt6). Production fixes:
  `im-hukiime-xim.c` (B47/B48), `im-hukiime.c` (B49), `hukiime_input_context.cpp/.h`
  (B50/B51). Live desktop effect needs release build + install + service restart.

### 8.36 2026-12-02 — B52: the Kotlin and Swift test suites (Phase 3 + Phase 4)

- [x] **Kotlin (Android)**: new `app/src/test/kotlin` — 25 JVM unit tests, all green
  (`export JAVA_HOME=/usr/lib/jvm/java-21-openjdk-amd64 && ./gradlew
  :app:testDebugUnitTest -x buildRustLibs`). Deps added to `app/build.gradle.kts`:
  `testImplementation junit:junit:4.13.2` + `org.json:json:20240303` — a REAL org.json
  is required because the unit-test android.jar only carries stubs that throw "Stub!".
- [x] **Test seams (behavior-preserving extraction)**: pure helpers moved into
  `internal companion object` blocks so no service/View/JNI is instantiated:
  `HukiimeIME.extractCinName`, `HukiimeIME.resolveSelkey(selkeys, spaceIsIndex0, key,
  page)` (the instance wrapper now passes `eng.selkeys()/eng.spaceIsIndex0()`),
  `HukiimeIME.counterRotateNavKey(rotation, keyCode)` (the instance wrapper reads the
  WindowManager rotation), `CandidateBarView.pageCount/pageSlice` (internal companion),
  `RustEngine.parseOutput` (moved to the companion; no instance state).
- [x] **What the tests pin**: the B11 `abs_index` mirror (space→0, selkeys +1,
  page*10 offset, B26/B27 non-selkey → null); `.cin` name precedence
  (%tcname > %cname > %ename, header scan stops at `%chardef begin`); the 8.3 landscape
  DPAD counter-rotation table (ROTATION_0/90/270); PAGE_SIZE=10 paging math
  (out-of-range page → empty, never a wrap); and `parseOutput` — every variant,
  nested `commit_and_compose`, malformed/unknown/missing-field → `None`, and the
  `\"`/`\\` escape decode (B49/B50 family, Kotlin side via JSONObject).
- [x] **B52** (test-found, characterized not fixed): `RustEngine.selkeys()` falls back
  to the literal string `'[]\-\"{}_ ` **with a trailing space** when the JNI returns
  null. With `spaceIsIndex0=false` that space resolves as a literal selkey at index 9.
  No real table reaches it (B19 strips whitespace from `%selkey`, and the daemon
  `abs_index` behaves the same way), so the behavior is **pinned by a test**, not
  changed. The macOS nil-fallback is `[]` (no such case).
- [x] **Swift (macOS)**: extracted the controller's pure math into
  `macos/Sources/CandidateLogic.swift` (`pageSlice` / `canPageUp` / `canPageDown` /
  `selkeyRelIndex` / `absIndex`, PAGE_SIZE=10 — the controller now calls these, same
  values as before, the private `pageSize` member is gone). `ImeOutput` gained
  `Equatable` (synthesized; enables XCTAssertEqual). New suite
  `macos/Tests/HukiimeTests.swift` (ImeOutput parser: all variants + malformed →
  `.none` + missing sub-fields → empty + `\"`/`\\` escapes; CandidateLogic: paging
  guards, selkey rel index both space modes, page offset). Makefile gained a `test`
  target that compiles ONLY `ImeOutput.swift + CandidateLogic.swift + Tests` (IMKit and
  the Rust FFI are not linked).
- **Verification status**: Kotlin 25/25 green + `assembleDebug` clean on this host.
  The Swift suite is **not compile-verified** — no Swift toolchain on Linux. On the Mac:
  `make -C macos test`, and re-run `make -C macos bundle` once (the controller refactor
  touches the production build).
- **Files:** `android/app/build.gradle.kts` (test deps); `android/app/src/test/kotlin/
  com/hukiime/ime/{RustEngineParseOutputTest,ImeLogicTest}.kt` (new);
  `HukiimeIME.kt` / `RustEngine.kt` / `CandidateBarView.kt` (seams, behavior unchanged);
  `macos/Sources/CandidateLogic.swift` (new), `ImeOutput.swift` (Equatable),
  `HukiimeInputController.swift` (calls CandidateLogic), `macos/Tests/HukiimeTests.swift`
  (new), `macos/Makefile` (`test` target).

---

### 8.37 2026-12-04 — B53: the Qt6 candidate window stole focus and wiped every composition

- **Problem:** regression after the 2026-12-02 deploy. In Qt apps Chinese input was reset
  on **every keystroke**: the preedit appeared then cleared at once, the candidate window
  died, each key started a new composition, and Space committed a raw space.
- **Reproduced end-to-end:** a minimal QLineEdit probe app on XWayland + xdotool key
  injection + a `socat` wire relay + an application-level event spy. The wire log showed
  the exact fault: after each `key_event` reply (`preedit` + `show_candidates`), the
  adapter sent **`deactivate` ×2 then `activate` ×2**. The daemon correctly resets the
  composition on Deactivate (the B2/B35 rules), so the next key started from an empty
  buffer.
- **Cause:** two facts stacked. (a) The candidate window was a `Qt::Popup`: showing it
  takes an X keyboard grab and activates the window, so Qt called
  `setFocusObject(nullptr)` (adapter → `deactivate`) and then restored the focus object
  (adapter → `activate`). (b) B45 (2026-12-02) added `hideCandidates()` to the `preedit`
  branch of `handleResponse`; every Chinese keystroke batch carries `preedit` +
  `show_candidates`, so the window went **hide→show per key** — the focus churn fired on
  every keystroke. Before B45 the window stayed shown between keys and only the first
  show churned (before any composition existed), which is why the fault survived from
  B33 (2026-09-01) unnoticed.
- **Fix (`hukiime_input_context.cpp`):** (1) the window type is now
  `Qt::ToolTip | FramelessWindowHint | WindowStaysOnTopHint` +
  `WA_ShowWithoutActivating` + `Qt::NoFocus` — it can never take focus or activate (the
  same choice fcitx5-qt makes for its candidate window). (2) `handleResponse` skips the
  B45 preedit hide when the same batch carries `show_candidates` (no pointless
  hide→show cycle; the stale-list hide for preedit-only batches is kept).
- **Test:** 2 new Qt6 unit tests — `candidateWindowB53NoFocusSteal` (window type +
  attributes) and `preeditBatchNoHideShowCycle` (a mixed batch keeps the window shown; a
  preedit-only batch still hides). Qt6 suite 25/25 (`ctest`). Live E2E after the fix:
  `a` → preedit 人, `4` → preedit **人四** (buffer kept), Space → commit **黛**; the wire
  log shows zero deactivate/activate churn; the English and mode-toggle flows are clean.
- **Deploy:** `cmake --build build` + `sudo install -m 755 build/libhukiime-qt-immodule.so
  /usr/lib/x86_64-linux-gnu/qt6/plugins/platforminputcontexts/` + restart Qt apps.
- **Files:** `crates/qt-immodule/hukiime_input_context.cpp` (window type + attributes,
  batch-aware preedit hide); `crates/qt-immodule/test_qt_unit.cpp` (2 new tests).

---

### 8.38 2026-12-15 — B54: the Qt6 request/reply pairing desynced forever after a dead or interrupted read

- **Problem:** the "one key late" symptom came back in Dolphin (Qt Wayland,
  `QT_IM_MODULE=hukiime`): every key showed the **previous** key's preedit and
  candidates. Example: Shift tap, then `s` showed nothing, `e` showed `s`'s
  candidates, `8` showed `e`'s. B53 (focus steal) was verified closed and the
  deployed plugin was the current build, so this was a different fault.
- **Evidence:** with a live wire relay + probe the clean-connection path was
  correct per key (preedit 革 → 革一, commit 黃 immediately). On the user's
  running Dolphin, `ss -xp` showed the plugin's socket fd with **no daemon-side
  peer** — the daemon had restarted and the plugin kept the dead connection.
- **Cause:** the Qt6 client treated a failed read as a harmless miss and kept
  the connection alive. Three paths kept or created stale bytes:
  (a) `readOneBatch` returned `{}` on EOF or the 5 s `SO_RCVTIMEO` failsafe
  **without** clearing `m_connected`; a reply that arrived late stayed in the
  socket and became the **next** request's reply — every later answer shifted
  by one slot forever. (b) The same read failure did not clear `m_batch_carry`
  (the B51 tail buffer), so stale tail bytes jumped the connection boundary.
  (c) `read()` interrupted by a signal (`EINTR`) returned mid-batch and lost
  the partial batch. The old code also never re-cleared carry in
  `connectSocket()`, so a reconnect started with the dead connection's bytes.
- **Fix (`hukiime_input_context.cpp`, connection hygiene):**
  (1) `connectSocket()` clears `m_batch_carry` — a new socket never starts with
  old bytes. (2) `readOneBatch`: retry on `EINTR`; on EOF or any other read
  failure mark `m_connected = false` and drop the carry, so the next
  `sendMessage` starts a fresh socket. (3) `sendMessage`: a `got_reply` flag —
  if the loop ended without ever seeing a `reply`-led batch (timeout, EOF, or
  the 8-push guard ran out), mark the socket dead and drop the carry. A reply
  we never consumed can never become another request's reply.
- **Test:** 5 new Qt6 unit tests — `carryClearedOnNewConnection`,
  `noStalePairingAfterReconnect` (real AF_UNIX listener at the resolved socket
  path; a new connection must not pair with the old connection's reply),
  `readErrorMarksConnectionDead`, `eintrRetriesRead` (SIGUSR2 sigaction with
  no `SA_RESTART`), `guardExhaustionForcesReconnect`. All 5 fail on the pre-fix
  code (verified with `git stash`) and pass after; the Qt6 suite is now 30/30.
- **Deploy:** `cmake --build build` + `sudo install -m 755
  build/libhukiime-qt-immodule.so
  /usr/lib/x86_64-linux-gnu/qt6/plugins/platforminputcontexts/` + restart Qt
  apps. After install, a daemon restart heals itself: the next key reconnects
  and pairing stays exact.
- **Files:** `crates/qt-immodule/hukiime_input_context.cpp` (connectSocket,
  readOneBatch, sendMessage); `crates/qt-immodule/test_qt_unit.cpp` (5 new
  tests, `make_listener` helper).

---

## 9. Fixed Bugs B1–B23 (all closed)

The B numbers are the same in this file and in `docs/STATUS.md`. All items below are `[x]`.

**High priority:**

- [x] **B1**: `server.rs` used `crate::PORT`, but nothing defined it — the Windows build of
      `hukiime-socket` failed. Fix: `pub const PORT: u16 = 51423;` in `hukiime-socket/src/lib.rs`.
- [x] **B2**: the `Deactivate`/`Activate`/mode-switch paths in `server.rs` did not clear
      `all_candidates`/`candidate_page` (only `NextEngine` did). After paging to page 2, losing and
      regaining focus, a selkey committed **old candidates**. Fix: `ServerState::reset_composition()`
      runs on all three paths.
- [x] **B3**: at page > 0, an out-of-range selkey fell through to the engine, whose `candidates` is
      the full list, so it committed the wrong (page 0) candidate. Fix: the daemon returns `None`
      and ignores the key.
- [x] **B4**: the Composing state took every selkey for selection unconditionally
      (`handle_composing`). This broke Dayi's `'` (selkey **and** root, the Hao radical) when the
      prefix had no candidates yet but a longer prefix existed. Fix: check `is_valid_prefix` for
      extension before selection (reactivated `TrieNode::is_valid_prefix`); 16 ime-core tests pass.
- [x] **B5**: **Qt6 inconsistency**: Ctrl+Space now sends `SetChineseMode` (it used to be the
      Shift-tap NUL sentinel); `handleResponse` has a `mode_changed` branch; the candidate display
      respects `space_is_index0`.
- [x] **B6**: **Wayland adapter socket reconnect**: `SocketClient::reconnect()` on write failure
      (retry once, same as GTK3/Qt6); the pending loop reconnects lazily when the socket is None;
      the next `Activate` re-syncs Config.

**Medium:**

- [x] **B7**: **Removed the `ToggleKey::Alt` option** (YAGNI). No adapter ever wired Alt (all forward
      `alt` to the app), so the daemon branch was code that never ran and `toggle_key="alt"` did
      nothing without a message. Wiring it would mean editing 3 languages (Wayland/C/Qt6) and risks
      taking app `Alt+key` shortcuts and Hyprland window operations. Removed the enum variant
      (`sidecar`) and the `switching.rs` arm; supported toggles are now `shift` / `ctrl+space` only.
- [x] **B8**: the engine no longer lets `'\x00'` (the solo-modifier sentinel) enter the buffer —
      `TableEngine::process_key()` absorbs it in every state before dispatch (it used to leave NUL
      garbage in Framework style).
- [x] **B9**: the English-mode `KeyEvent` catch-all now returns `None` for `is_ascii_control()` keys
      (for example vertical tab `\x0b`) instead of committing them as literal text.
- [x] **B10**: `SetChineseMode` with the same value now does nothing (returns `Passthrough`) — no
      buffer clear, no `ModeChanged`.
- [x] **B11**: the selkey index formula `space_is_index0 ? idx+1 : idx` was duplicated in 4 places —
      extracted to `sidecar::abs_index()` + `SelectionConfig::abs_index()`; the Kotlin side has a
      mirror note.
- [x] **B12**: `hukiime-socket` Cargo.toml: the `cin-parser` dependency moved to
      `[dev-dependencies]` (only tests use it); `libc` moved to
      `[target.'cfg(unix)'.dependencies]` (the getuid path only).
- [x] **B13**: `load_slots` ignored engines.toml parse errors — now it stops with an error (the file
      is authoritative); an empty engines.toml or an all-entries-failed case also stops instead of
      quietly falling back to the CLI arguments.
- [x] **B14**: `hukiime-ctl`: a duplicate `add` overwrote table files and appended a duplicate entry
      — now it stops with `already registered as engine [i]; use hukiime-ctl remove {i} first`;
      `remove` deletes the table files but only inside the tables dir and only when no other
      registered engine uses them (the user's original .cin is never touched).
- [x] **B15**: `eprintln!` candidate logging in the production path (server.rs) — removed (both
      ShowCandidates sites); connection/parse operational logs stay.
- [x] **B16**: unused config: `CinTable.maxkey`, `CommitConfig.auto_full_up`,
      `SelectionConfig.endkeys` — removed (all were parsed but never used by the engine; the
      `%maxkey`/`%endkey` directives are now ignored, and existing keys in a toml still parse and are
      dropped).
- [x] **B17**: Android JNI double release — see 8.12.
- [x] **B18**: Android: the `/sdcard/input.cin` auto-import broke on API 33+ (permission dead). Fix:
      read from `getExternalFilesDir(null)` instead (the per-app external dir, no permission needed,
      still `adb push`-able on Android TV); dropped the now-unused `READ_EXTERNAL_STORAGE`.

**Low / robustness:**

- [x] **B19**: CinParser `%selkey` parsing now filters whitespace (`%endkey` was removed in B16); a
      stray space or tab in the value no longer becomes a selkey.
- [x] **B20**: Multi-client: two apps (for example two GTK/Qt windows) both connected and shared ONE
      global `ServerState` (buffer + candidates + page + mode) — any app's `Activate`/reset cleared
      the other app's in-progress composition. Fixed 2026-08-31: **full per-client (per-connection)
      state** — `ServerState` is now a read-only shared engine template (`Arc<ServerState>` with
      `slots: Vec<EngineSlot>`); each socket connection gets its own `ClientState` (its own
      `TableEngine` cloned through `ImeEngine::clone_box()`, its own `all_candidates` /
      `candidate_page` / `current`). `NextEngine`/`GetStatus`/`GetEngines` are per client.
      `ImeEngine` gained `Sync` (needed for `Arc` across tasks) + `clone_box()`; `Clone` was added to
      `SidecarConfig` (+subconfigs)/`CinTable`/`TrieNode`. The server no longer needs `Mutex` (one
      task owns one client). 2 new server.rs tests (independent buffer across clients, per-client
      mode). Note: the mode part was later reversed by B35 (mode is now shared globally). The old
      investigation plan in section 10 is SUPERSEDED.
- [x] **B21**: `config_dir()` / `tables_dir()` now return `anyhow::Result<PathBuf>` and report an
      error when HOME is not set (they used to fall back to `/tmp` without a message).
- [x] **B22**: ime-core unit tests — see 8.28.
- [x] **B23**: Android multi-ABI + `loadLibrary` guard — see 8.13.

---

## 10. B20 Investigation (2026-08-31) — SUPERSEDED by the B20 implementation

Kept for history. The conclusions below are still true; the plan was implemented as described,
except that B35 later made the mode shared globally.

**Goal:** stop two apps from sharing one global composition. Each connection gets its own state.

**Adapter/connection model (verified):**

- **GTK3** (`im-hukiime.c`): one socket per app process (`sockfd` per `HukiimeIMContext`); opens on
  `focus_in`, closes on `focus_out` + an 80 ms debounce or on finalize. Multiple GTK apps →
  **multiple concurrent daemon connections**.
- **Qt6** (`hukiime_input_context.cpp`): one socket per app process (`m_sockfd` per
  `HukiimeInputContext`); opens on the first message, closes only in the destructor. Multiple Qt
  apps → **multiple concurrent connections**.
- **Wayland** (`hukiime-wayland/src/lib.rs`): **one** persistent socket + **one**
  `zwp_input_method_v2` instance serves ALL apps one after another (the compositor routes focus to
  that single `im`); `state.active: bool` is one global flag. To the daemon, Wayland is **always one
  client** — per-client = per-connection reduces to one.

**Conclusion:** the natural unit of per-client state = **one daemon socket connection**. This is
true for all three adapters (Wayland just always has exactly one).

**Refactor plan (server.rs), as implemented:**

- `ServerState` keeps **read-only engine definitions** (table/config/selkeys) as a shared template
  `slots: Vec<EngineDef>` + no global `current`/`all_candidates`/`candidate_page`.
- New `ClientState` (per connection): its own `TableEngine` + `all_candidates` + `candidate_page` +
  `current` (engine index) + (at the time) `chinese_mode`. Built by cloning the shared definition
  for the chosen engine.
- `handle_client` gets a `ClientState` (not the shared `Arc`) created at connect time;
  `process_message(msg, client: &mut ClientState)`.
- `ClientMessage::NextEngine`/`GetStatus`/`GetEngines` became per client (each app can be on a
  different engine).
- `Clone` was needed on: `SidecarConfig` (+`ModeConfig`/`SelectionConfig`/`CommitConfig`),
  `CinTable`, `TrieNode` — all recursive clone, no trait bound (`Send` still holds).

**Out of scope at the time:** per-client `chinese_mode` global sync (two apps independently in
zh/en — seen as desirable, not a bug). B35 (2026-09-02) later chose the opposite: one shared mode.

---

## 11. Architecture Quick-Reference

```
cin-parser (zero-dep) ─┐
sidecar (TOML schema) ──┼→ ime-core (ImeEngine trait + TableEngine state machine)
                        │         ↓
                  hukiime-socket (protocol + tokio server + multi-engine + hot reload)
                        ↓
        ┌──────────────┼──────────────┬──────────────┬──────────────┐
   hukiimed/ctl   hukiime-wayland    GTK3 (.c)      Qt6 (.cpp)     XIM (.c, xcb-imdkit)
                    (zwp_ime +        (GtkIMContext)  (QPlatformInput) (XIM server)
                     virtual_kbd)
   hukiime-tray (SNI, polls GetStatus every 250 ms)
   hukiime-test (socket integration test)

   Bypass: hukiime-android (JNI cdylib, engine inside the IME process, no daemon)
           hukiime-macos  (C ABI cdylib + Swift IMKit, no daemon)
```

Key code locations:

| Topic | Location |
|---|---|
| Property invariants (pins B2/B3/B4/B8/B20/B24/B25/B26/B27/B29/B30/B38 classes + the dead-buffer matrix) | `crates/ime-core/src/properties.rs` |
| State machine enum + evaluate() quad-split | `crates/ime-core/src/lib.rs:7,244` |
| Ambiguous selection (selkey/root conflict) | `crates/ime-core/src/lib.rs:136-205` |
| `CommitAndCompose` (implicit select) | `crates/ime-core/src/lib.rs:14` (def), evaluate (trigger) |
| Per-client state (B20) | `crates/hukiime-socket/src/server.rs:152` (ClientState), `:138` (clone_slot) |
| process_message main state machine (per-client) | `crates/hukiime-socket/src/server.rs:393` |
| Pagination interception (page>0 selkey) | `crates/hukiime-socket/src/server.rs:567,587` |
| NextEngine cycle (shared index, KI-6) | `crates/hukiime-socket/src/server.rs` (`set_engine_index` + `engine_rx` arm) |
| Shift-tap NUL sentinel | `crates/hukiime-socket/src/switching.rs:19` (`detect_switch`) |
| Wayland key routing (14 branches) | `crates/hukiime-wayland/src/lib.rs:838-1030` |
| Sticky routing (forwarded_keys) | `crates/hukiime-wayland/src/lib.rs:553,850-852` |
| Candidate popup (double-buffer, hide = attach null) | `crates/hukiime-wayland/src/lib.rs:233-425` |
| Android JNI bridge | `crates/hukiime-android/src/lib.rs` (11 static natives) |
| IME service + key handling | `android/app/src/main/java/com/hukiime/ime/HukiimeIME.kt` |
| Touch keyboard (canvas) | `android/app/.../DayiKeyboardView.kt` |
| Candidate bar (swipe paging) | `android/app/.../CandidateBarView.kt` |
| macOS FFI bridge (13 C exports) | `crates/hukiime-macos/src/lib.rs` + `crates/hukiime-macos/hukiime_macos.h` |
| macOS IMKit adapter | `macos/Sources/` — 7 Swift files, about 840 lines |

---

## 12. Roadmap

### Medium Term

- [ ] xkbcommon integration (the US keyboard layout is now hardcoded in the Wayland adapter)
- [x] GTK3 candidate window: a vertical list that matches Qt6 (B33) and Wayland (B34, 2026-09-02)
- [x] XIM server support (for Wine/XWayland apps) — the `crates/xim-immodule/` adapter is **fully
      done**: all `test_xim_client` scenarios pass (both the zh preedit and the en commit paths);
      the **CJK mojibake is fixed** (encoding negotiation CT/UTF8, `wire_encode()`) and verified in
      xterm; **editing-key idle forward is verified** (2026-09-13): after a commit, forwarding
      BS/Space/Del/Tab back to the app is correct behavior (see XIM note 10/11 below), the user
      confirmed "the app editing normally is enough", and `editing_key_scenarios()` passes for all
      4 keys with 2 forwards each; the **candidate window is E2E verified** (2026-09-16): a
      self-drawn cairo popup at the pointer, Space slot 0 commits `ａ` U+FF41, `xwininfo` shows the
      60x56 override-redirect window; **PgUp/PgDn paging is E2E verified** (2026-09-16): `x`
      (11 candidates) page0 n=10 / page1 n=1 / page0, keys consumed; im-config + systemd installed
      (2026-09-20); the **Wine live test passed** (2026-09-20, `wine notepad.exe` types Chinese via
      XWayland `:1`)
- [x] Android: handle a `.cin`/`.toml` reload without restarting the IME (2026-08-31)
- [x] hukiimed: hot reload on a `.cin`/`.toml`/`engines.toml` change without restarting the daemon
      (B28, 2026-09-01)
- [ ] Traditional→Simplified output mode: convert on commit. The character lookup table comes from
      an OpenCC dictionary. The UI gets a toggle. The code is shared in ime-core.

### Long Term

- [ ] Chewing (Bopomofo) integration (`ChewingEngine: ImeEngine`)
- [ ] Windows TSF adapter (the skeleton is done on `windows-dev`; still needed: preedit + candidate
      window + testing on a VM)
- [x] macOS IMKit adapter — **done and merged into `master`** (2026-10-14, see 8.29). Still to do:
      review the macOS adapter for the B38–B42 class of fixes
- [ ] iOS keyboard extension

---

## 13. Known Issues

1. **Keyboard layout**: the Wayland adapter uses a hardcoded US keyboard evdev mapping.
2. ~~**Restart key flood**: restarting `hukiime-wayland` while keys are physically held makes the
   Wayland compositor replay buffered key events to the terminal.~~ — **RESOLVED (2026-10-06)**:
   see 8.27. SIGKILL or a crash still replays (unavoidable).
3. ~~**Multi-engine reload**: adding or removing engines with `hukiime-ctl` needed a hukiimed
   restart.~~ — **RESOLVED (B28, 2026-09-01)**: `hukiimed` polls the config files and calls
   `ServerState::install()` on a change, so `.cin`/`.toml`/`engines.toml` edits hot-reload live.
4. **Wine/XWayland**: the XIM adapter `im-hukiime-xim` is complete (`crates/xim-immodule/`) and E2E
   verified — all `test_xim_client` scenarios pass (both the zh preedit and the en commit paths);
   the **candidate window + PgUp/PgDn paging are implemented and E2E verified** (2026-09-16);
   im-config/systemd are installed (2026-09-20); the **Wine live test passed** (2026-09-20).
5. ~~**Qt6 first Shift**: the first Shift after focusing may not change the mode.~~ — **RESOLVED
   (B32, 2026-09-01)**: the Qt6 module now uses a 350 ms `QTimer` tap-detection fallback, so a lone
   Shift changes the mode even when Qt drops the *release* event after focus; a Shift+letter combo
   (a letter pressed before the release) correctly does **not** change the mode.
6. ~~**Tray right-click does not change the typing app's engine**~~ — **RESOLVED (KI-6,
   2026-10-14)**: see 8.30. The engine index is now shared globally, like the mode (B35).

---

## 14. Environment

- OS: Debian GNU/Linux forky/sid
- WM: Hyprland 0.54.3
- Rust: 1.93.1 / GTK3: 3.24.52 / Qt6: 6.10.2
- Terminals: terminator, foot
- Browser: firefox

---

## 15. Notes for AI assistants

1. After a change to C (`im-hukiime.c`): `make && sudo install` + update the immodules cache.
2. After a change to Rust: run `cargo build` to verify before you continue.
3. After a change to Qt (`qt-immodule`): `cmake --build build && sudo install`.
4. Testing: start `hukiimed` first, then `hukiime-wayland` (separate terminals).
5. Socket path: `/run/user/1000/hukiime.sock` (the `HUKIIME_SOCKET` variable can override it).
6. Use `hukiime-test` for socket-layer integration tests (no GUI needed).
7. Wayland keycode = evdev code (**do NOT subtract 8**).
8. The Hyprland `done` event has no serial parameter.
9. Before a Python replace: run `print('found:', old in content)` to verify.
10. Qt6 plugin path: `QT_PLUGIN_PATH` must point to the **parent** of `platforminputcontexts/` (a
    flat directory quietly falls back to the system-installed plugin).
11. The Qt6 candidate window is a vertical list anchored near the focused widget
    (`cursorAnchorGlobal()`), not at the screen bottom-center (B33).
12. Avoid `sed -i 'Na\...'` inside macros — use a Python replace instead.
13. `delete_surrounding_text` does not work for terminals — use virtual keyboard keycodes.
14. The key routing decision happens in the Wayland adapter BEFORE it sends to the daemon.
15. `forwarded_keys` must NOT be cleared on Activate/Deactivate (sticky routing across focus
    switches).
16. Selkeys come from the `.cin` file first; the toml is the fallback.
17. PgUp = evdev 104, PgDn = evdev 109; they are routed as `ClientMessage::PageUp`/`PageDown` (not
    as a KeyEvent).
18. `mods_locked` must be part of `cur_mods` so Caps Lock works correctly.
19. Qt6 module: `setFocusObject` must call `QPlatformInputContext::setFocusObject` for correct IM
    initialization.
20. Temp files go to `/tmp/ramdisk/`, not `/tmp/`.
21. Multi-engine config: `~/.config/hukiime/engines.toml` has priority over the CLI arguments.
22. `EngineSlot` is the per-engine unit in `ServerState.slots`; the active engine index is
    **shared** on `ServerState` (KI-6); `ClientState.current` is a per-connection mirror of it.
23. `SetChineseMode` uses the struct variant `{ chinese: bool }` — a serde internally-tagged enum
    cannot serialize a newtype variant that holds a primitive (bool, int, ...).
24. Ctrl+Shift detection: put it in the `ctrl_held && is_shift_key` branch, before the
    `ctrl_held || alt_held` forward.
25. Tray SNI: left-click = change zh/en (`SetChineseMode`), right-click = `NextEngine` (shared
    engine index, KI-6); the icon comes from a PNG or the text fallback.
26. Icon search order: `~/.config/hukiime/icons/{stem}.png` → `~/Projects/hukiime/icons/{stem}.png`.
27. `hukiime-ctl add --portal` uses zenity (which wraps the XDG portal on modern desktops).
28. After a release rebuild: `cargo build --release -p hukiime-cli -p hukiime-tray`; install
    hukiimed, hukiime-wayland, hukiime-ctl, hukiime-tray.
29. The mode popup (`pending_popup`) waits until the user releases Ctrl —
    `zwp_input_popup_surface_v2` needs a valid cursor rectangle.

### Windows-specific notes

1. Windows TSF development is on branch `windows-dev`.
2. TCP socket port: `51423` (defined as `PORT` in `hukiime-socket/src/lib.rs`).
3. Build on a Windows VM: `cargo build -p win-tsf` (needs the MSVC toolchain).
4. Register the DLL: `regsvr32 win_tsf.dll` / unregister: `regsvr32 /u win_tsf.dll`.
5. The `win-tsf` crate has `#![cfg(windows)]` — it compiles as an empty library on Linux.
6. TSF TODO: preedit through `ITfComposition`, a candidate window (Win32 popup), and
   `delete_surrounding` through `SendInput`.

### Android-specific notes

1. Build: `cd android && export JAVA_HOME="/usr/lib/jvm/java-21-openjdk-amd64" && ./gradlew assembleDebug`
2. Needs `openjdk-21-jdk-headless` (a JRE alone has no `javac`).
3. The Rust .so is built **automatically**: `./gradlew buildRustLibs` runs `cargo ndk` for all ABIs
   (arm64-v8a, armeabi-v7a, x86_64) and copies them into
   `android/app/src/main/jniLibs/`; `assembleDebug` depends on it. It skips a rebuild when no
   `crates/**` source file is newer than the installed `.so` (cargo stays the source of truth). The
   `cargo-ndk` binary runs as a `cargo` subcommand (`cargo ndk …`), not a standalone `ndk`.
4. `.cin` and `.toml` are NOT bundled — the user imports them with SetupActivity into `filesDir`.
5. `KEY_MODE_TOGGLE = '\x00'` (nul), not space — this avoids a conflict with the space bar.
6. The Android candidate selkey is page-aware: `page * 10 + relIdx`, committed directly (it goes
   around the engine). The intercept guard is `candidates.isNotEmpty() && !eng.canExtend(key)`
   (B26/B27).
7. Engine `candidates()` returns empty in the Ambiguous state; press space after the key to get
   candidates. (Note: this line describes the old behavior; since 2026-05-13 the Ambiguous state
   shows candidates at once — see 8.4.)
8. Android SDK: `~/android-sdk/`, NDK: `28.0.13004108`, API: 34.
9. Samsung One UI 7 suppresses `onCreateCandidatesView` / `setCandidatesViewShown` — do NOT use the
   system candidates view; always put the candidates inside the input view instead.
10. `onEvaluateInputViewShown()` is overridden to return `true` — the input view is always shown (a
    compact 1-row view when a physical keyboard is connected).
11. Physical keyboard mode: CandidateBarView shows [中/EN] + the IME name (Chinese only) + the
    candidates, all in one row; a [中/EN] tap changes the mode through the `onModeToggle` callback.

### macOS-specific notes

1. Build: `make -C macos bundle` (it builds `crates/hukiime-macos` as a cdylib, then the Swift .app,
    then copies to `~/Library/Input Methods/`).
2. Bundle id `com.hukiime.inputmethod.dayi`, display name 虎崎輸入法, minimum macOS 14.0.
3. The engine is reached through the C ABI in `crates/hukiime-macos/hukiime_macos.h`
   (13 exports). There is no daemon and no socket.
4. PgUp = 116, PgDn = 121 (macOS virtual key codes).
5. The candidate list is the system `IMKCandidates`, fed only the current page, with an
   `isChangingPage` guard.
6. `chineseMode` is per `IMKInputController` (per app); the menu-bar `NSStatusItem` can disagree
   with the focused app.
7. Engines come from `~/Library/Application Support/Hukiime/engines.toml`.
8. This branch's **B37** is the macOS page>0 selection fault (fixed with `!canExtend`). It is a
   different bug from master's B37 (the tray boot icon).

### XIM-specific notes

1. Build: `cd crates/xim-immodule && make` (`-l xcb-imdkit -l xcb-util -l xcb`); `make all` builds
   both the server and the test client.
2. X keycode = evdev + 8 (US: h=43, a=38, ==21, Space=65, Shift_L=50, Ctrl_L=37, C=46).
3. Modifier masks: `XCB_MOD_MASK_SHIFT=1`, `XCB_MOD_MASK_CONTROL=4`, `XCB_MOD_MASK_1=8`.
4. Imdkit sync protocol: the client side answers every `SYNCHRONOUS` message with `sync_reply`
   (three auto-ack sites in `clientprotocolhandler.c`) — the IM side uses `use_sync_mode=true` /
   `use_sync_event=false`, there is no deadlock, and pumping X events is enough.
5. `client->sync` is set only during an IM→client pass-through forward (`imdkit.c:846`);
   `_xcb_im_handle_sync_reply` clears it.
6. The XIM side **drops** solo-Shift (the push model cannot receive the release event); only
   Ctrl+Space mode switching is supported.
7. **Candidate window** (2026-09-16): `show_candidates` draws its own `override_redirect` cairo
   popup anchored at the X pointer (`XQueryPointer`); the IM draws the daemon's page slice, the
   client never receives a candidates callback, and selection stays on the physical selkeys. Window
   geometry `60 x (n*28)`; E2E verified `=a` → `[ａ Ａ]`, Space slot0 commits `ａ` U+FF41.
8. **CT-through commit** (2026-09-16): imdkit's `_xcb_xim_handle_commit` passes the wire bytes to
   `commit_string` without transcoding — against COMPOUND_TEXT the client callback sees CT-escaped
   bytes (for example `ａ` → `1b 25 47 ef bd 81 1b 25 40`), not raw UTF-8. Tests assert the routing
   (R_COMMIT) on the client + the exact character on the server log's pre-CT UTF-8 hexdump.
9. **PgUp/PgDn** (2026-09-16): `route_press` routes XK 112/117 to the daemon as
   `{"type":"page_up"}` / `{"type":"page_down"}` (im-hukiime-xim.c:597); the daemon slices
   `all_candidates` at `PAGE_SIZE=10` (server.rs:380-384); the adapter consumes the paging keys
   (the client sees `R_NONE`).
10. Startup: start the daemon first, then `DISPLAY=:1 ./im-hukiime-xim &`, finally
    `XMODIFIERS=@im=hukiime-xim <x11-app>`.
11. `test_xim_client` is a programmatic E2E test (it synthesizes an `xcb_key_press_event_t` and
    feeds it to the server through `xcb_xim_forward_event`; no xdotool/GUI needed).
12. **XIM encoding negotiation** (needed for CJK): commit/preedit must go through `wire_encode()`,
    which transcodes per `g_chosen_im_enc` (UTF-8 goes as-is, CT goes through
    `xcb_utf8_to_compound_text`). Do NOT pass NULL for the locale argument of
    `xcb_utf8_to_compound_text`; on an XLC failure fall back to raw UTF-8 to keep ASCII safe.
    `main()` calls `xcb_compound_text_init()` first.
13. **Local X server live keymap verified with `xmodmap -pke`** (US, 2026-09-12): q=24…p=33,
    a=38…l=46, `'`=48, z=52…m=58, `=21`, space=65, BS=22, Tab=23, Return=36, Del=119, ←=113. The
    routing gate `im-hukiime-xim.c:438` for BS/Space/Del/Return/ESC: `!(chinese_mode && composing)`
    → forward back to the app — **after a commit (composing=false) these keys already belong to the
    app's editing**, not a bug.

---

## 16. Coding Guidelines

**Think Before Coding** — state your assumptions, ask when you are unsure, and present the options
before you choose one.

**Simplicity First** — implement only what was asked. Do not add abstractions for future needs.

**Surgical Changes** — change only what is needed. Keep the existing style.

**Goal-Driven** — verify with `cargo build` / `make` after each change. For a multi-step task, write
the plan first.
