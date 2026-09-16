# hukiime IME Framework Development Guide

## Project Overview

hukiime is a Taiwanese IME framework written in Rust for Linux Wayland.
Goal: standalone IME server without fcitx5/ibus dependency, cross-platform (Linux/Windows/macOS/iOS/Android).

Author: Huki (虎崎), primarily uses Dayi 3-key input method (大易三碼).

---

## Project Structure

```
hukiime/
├── crates/
│   ├── cin-parser/          # Parse .cin input method tables
│   ├── sidecar/             # IME behavior config (TOML)
│   ├── ime-core/            # ImeEngine trait + TableEngine state machine
│   ├── hukiime-cli/
│   │   └── src/bin/
│   │       ├── hukiimed.rs          # Main daemon (socket server)
│   │       └── hukiime-wayland.rs   # Wayland IME adapter
│   ├── hukiime-socket/      # Unix socket protocol (daemon ↔ adapter)
│   ├── hukiime-wayland/     # zwp_input_method_v2 implementation
│   ├── hukiime-test/        # Integration test tool
│   ├── gtk-immodule/        # GTK3 IM module (C)
│   │   ├── im-hukiime.c
│   │   └── Makefile
│   ├── qt-immodule/         # Qt6 IM module (C++)
│   │   ├── hukiime_input_context.h
│   │   ├── hukiime_input_context.cpp
│   │   ├── hukiime_plugin.cpp
│   │   ├── hukiime.json
│   │   └── CMakeLists.txt
│   └── xim-immodule/        # XIM server adapter for X11/XWayland/Wine (C, libxcb-imdkit)
│       ├── im-hukiime-xim.c
│       ├── test_xim_client.c
│       └── Makefile
```

---

## Branch Strategy

- `main` — clean history, ready for GitHub release
- `master` — daily development

When features are stable, squash commits and merge to `main`.

---

## Architecture

### Data Flow

```
App (GTK3)                   App (Qt6)                    App (foot/terminator/GTK4)   App (X11/Wine)
    ↓ GTK_IM_MODULE=hukiime      ↓ QT_IM_MODULE=hukiime       ↓ GTK_IM_MODULE=wayland        ↓ XMODIFIERS=@im=hukiime-xim
im-hukiime.so               libhukiime-qt-immodule.so    Hyprland Compositor          im-hukiime-xim (XIM server)
    ↓ Unix socket                ↓ Unix socket                ↓ zwp_input_method_v2          ↓ Unix socket
                    hukiimed (daemon)
                          ↓
                    ImeEngine trait
                          ↓
                    TableEngine (Dayi) / ChewingEngine (future)
```

### Socket Protocol

**Client → Daemon (ClientMessage):**
- `KeyEvent { key: char, modifiers: Modifiers }` — key event
- `Activate` — input field focused
- `Deactivate` — input field lost focus
- `SetChineseMode(bool)` — framework mode switch
- `PageUp` — page through candidates (previous page)
- `PageDown` — page through candidates (next page)

**Daemon → Client (ServerMessage):**
- `Commit { text }` — send text to app
- `Preedit { text }` — update composition area
- `ShowCandidates { candidates }` — show candidate list (current page only, max 10)
- `ModeChanged { chinese }` — mode switch notification
- `DeleteSurrounding { offset, nchars }` — delete surrounding text (offset<0=Backspace, offset=0=Delete)
- `Config { selkeys, space_is_index0 }` — sent on Activate to sync adapter state
- `Reset` — clear composition buffer
- `Reply` — batch marker (see below); never a payload, never applied by clients
- `None` — do nothing

**Batch wire format (reply-marker protocol, supersedes the bare None-sentinel-only convention above):**
Every server→client transmission is a **batch** — a run of `ServerMessage` JSON lines ending with a `{"type":"none"}` sentinel. Two Kinds of batch:
- **Reply batch** (answer to the client's just-sent request): **first line is `{"type":"reply"}`**, then the payload messages, then `none`.
- **Push batch** (server-initiated, e.g. tray flips shared zh/en mode, hot reload): **no leading `reply` marker** — first line is the payload — then `none`.

Clients MUST read batch-by-batch and only stop once they've consumed a **reply**-led batch (a push batch is applied inline, then they keep waiting). This is what keeps a push queued ahead of a reply from being mistaken for the reply (the one-key lag / off-by-one desync). All three desktop adapters implement this:
- Wayland adapter: `SocketClient::read_reply()` (block until reply) + `drain_pushes()` (non-blocking `poll(fd,0)` for out-of-band pushes).
- GTK3: `read_and_apply_reply()` (`im-hukiime.c`).
- Qt6: `readOneBatch(bool *is_reply)` + `sendMessage()` loop (`hukiime_input_context.cpp`), `is_reply` classified from the first *complete line* (not the first recv chunk).

---

## Key Design Decisions

### .cin Format

Standard .cin directives parsed by cin-parser:
- `%selkey` — selection key list (read into `CinTable.selkey`)
- `%space_style` — gcin extension: 1=space selects index 0 (Dayi/Boshiamy), 2=Cangjie

Priority: **cin file > toml**. In `hukiimed.rs`, after parsing both files:
```rust
if !table.selkey.is_empty() { config.selection.selkeys = table.selkey.clone(); }
if let Some(space_style) = table.space_style { config.selection.space_is_index0 = space_style == 1; }
```

### Sidecar (dayi3.toml)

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

### Dayi 3-key Special Behaviors

1. **Extended mode**: `=` key enters extended mode (`selkeys` stay active as selectors)
2. **Ambiguity**: candidates exist AND longer prefix exists → wait, Space confirms sequence
3. **Implicit selection**: when candidate window open, pressing a root key auto-selects first candidate, that key starts next character
4. **selkey/root conflict**: `'` is both selkey(index 1) and root key (號); a selkey that can form a valid longer entry **extends the buffer first** (extension wins, B4/B25 — gcin/xcin/PIME convention), it only selects a candidate when no extension exists

### ImeEngine State Machine

```
Idle → Composing → Ambiguous ⇄ CandidateOpen → Idle
Any state + ESC → Idle
```

### Pagination

- `ClientState` (per connection, B20) holds `all_candidates: Vec<String>` and `candidate_page: usize`
- `PAGE_SIZE = 10`; `ShowCandidates` always sends current page slice only
- On selkey press with `candidate_page > 0`, server intercepts and applies page offset:
  `abs_idx = candidate_page * PAGE_SIZE + rel_idx`
- `all_candidates` cleared on Commit, Reset, and Activate
- PgUp = evdev 104, PgDn = evdev 109 (X11 keycode = evdev + 8)

### Wayland Adapter Key Routing Rules

The adapter decides what to forward vs send to daemon **before** anything else:

```
Ctrl+Space                              → toggle Chinese mode (SetChineseMode), consumed
Has Ctrl or Alt (other)                 → forward (vk), press+repeat+release
Shift key (tap = lone press+release)    → send to daemon (mode toggle)
Shift key (held = repeat fires)         → modifier only, tap cancelled
English mode                            → forward (vk), all keys
PgUp / PgDn                            → ClientMessage::PageUp/PageDown to daemon
Chinese mode + root/selkey keys         → daemon (initial press only, skip repeat)
Chinese mode + control keys (BS/Enter/ESC/Del/Space) + composing → daemon
Chinese mode + control keys + not composing → forward (vk)
Other keys (arrows, Tab, Caps, etc.)   → forward (vk), press+repeat+release
```

Key implementation notes:
- `keys_down: HashSet<u32>` tracks physical key state for repeat detection
- `forwarded_keys: HashSet<u32>` records routing decision at initial press; repeat/release
  follow the same path (sticky routing). **NOT cleared on Activate or Deactivate.**
- Ctrl/Alt state updated immediately from Key events (keycodes 29/97/56/100)
- `ctrl_held` also checks `cur_mods` bits (snapshot at event time) for reliable detection
- `pending_forward` stores `(time, key, state, mods_snapshot)` — mods sent to vk before each key
- `mods_locked` tracked from Modifiers events and included in `cur_mods` (fixes Caps Lock)
- Daemon receives only initial press, never repeat or release
- `keys_down` is cleared on Activate

### Cursor Rectangle

`zwp_input_popup_surface_v2` position is managed automatically by the compositor.
Apps send `set_cursor_rectangle` to compositor via `zwp_text_input_v3`, and compositor
positions the popup accordingly. No additional implementation needed in hukiime.

### Wayland Notes

- **Keycode**: `zwp_input_method_keyboard_grab_v2` gives **evdev code** (NOT X11 keycode!)
  - X11 keycode = evdev + 8, `wev` shows X11 keycode — **do NOT subtract 8**
- **Done event**: Hyprland version has **no serial parameter** (differs from spec)
- **Grab timing**: create keyboard grab in `Done` event, not `Activate`
- **Never block event loop**: socket comms go in pending queue, processed after `blocking_dispatch` returns
- **delete_surrounding_text is ineffective** for terminals; use `zwp_virtual_keyboard_v1` to send actual Backspace/Delete keycodes
- **Protocol XML**: use Hyprland's version:
  `/home/huki/Debian-Hyprland/build/src/Hyprland/protocols/input-method-unstable-v2.xml`
  Must also include `text-input-unstable-v3.xml`

### App Setup

**terminator:** Set `GTK_IM_MODULE=wayland` in Preferences → Profiles → Command → environment.

**firefox:** Works via `zwp_text_input_v3` through `hukiime-wayland`, no extra config needed.

---

## Running

```bash
# Development (two terminals)
cargo run -p hukiime-cli --bin hukiimed -- \
  crates/cin-parser/tests/data/dayi3.cin \
  crates/sidecar/tests/data/dayi3.toml
cargo run -p hukiime-cli --bin hukiime-wayland

# Install GTK3 module
cd crates/gtk-immodule
make && sudo install -m 755 im-hukiime.so \
  /usr/lib/x86_64-linux-gnu/gtk-3.0/3.0.0/immodules/
sudo /usr/lib/x86_64-linux-gnu/libgtk-3-0/gtk-query-immodules-3.0 --update-cache

# Install Qt6 module
cd crates/qt-immodule
cmake -B build -DCMAKE_BUILD_TYPE=Release
cmake --build build
sudo install -m 755 build/libhukiime-qt-immodule.so \
  /usr/lib/x86_64-linux-gnu/qt6/plugins/platforminputcontexts/

# Use Qt6 module
QT_IM_MODULE=hukiime <qt-app>

# Install XIM server (X11 / XWayland / Wine apps)
cd crates/xim-immodule
make                                    # 編譯 im-hukiime-xim + test_xim_client
sudo install -m 755 im-hukiime-xim /usr/local/bin/
DISPLAY=:1 im-hukiime-xim &             # 起 XIM server（需 daemon 已跑）
XMODIFIERS=@im=hukiime-xim <x11-app>    # 跑 X11 app
DISPLAY=:1 ./test_xim_client            # 自動 E2E 測試（不需 xdotool）

# systemd (production)
systemctl --user start hukiimed hukiime-wayland
systemctl --user stop hukiimed hukiime-wayland
systemctl --user restart hukiimed hukiime-wayland
systemctl --user status hukiimed hukiime-wayland

# After release rebuild
cargo build --release -p hukiime-cli -p hukiime-tray
systemctl --user restart hukiimed hukiime-wayland hukiime-tray

# Multi-engine setup
hukiime-ctl add /path/to/dayi3.cin               # toml optional, uses built-in defaults
hukiime-ctl add /path/to/dayi3.cin /path/to/dayi3.toml  # with explicit toml
hukiime-ctl list
hukiime-ctl add --portal   # GUI file picker via zenity (toml pick cancellable)
hukiime-ctl remove 1

# Service files
~/.config/systemd/user/hukiimed.service
~/.config/systemd/user/hukiime-wayland.service
~/.config/systemd/user/hukiime-tray.service
# hukiime-wayland.service has ExecStopPost=/bin/sleep 0.5 to let key events drain
```

---

## TODO

### Completed ✓
- [x] CinParser + TrieNode (prefix lookup, ambiguity detection)
- [x] Sidecar schema (TOML)
- [x] ImeEngine + TableEngine state machine
- [x] hukiime-test integration test tool
- [x] Unix socket server + SwitchingManager
- [x] GTK3 IM module (im-hukiime.so)
- [x] zwp_input_method_v2 (foot/terminator native Wayland)
- [x] Implicit selection (CommitAndCompose)
- [x] Shift toggle zh/en mode
- [x] Backspace/Delete (via zwp_virtual_keyboard_v1)
- [x] Arrow keys / Tab / Home / End forwarding
- [x] Enter key passthrough
- [x] Candidate window Wayland (zwp_input_popup_surface_v2 + cairo)
- [x] Candidate window GTK3 (GtkWindow popup)
- [x] terminator / firefox support
- [x] Ctrl/Alt combos passthrough
- [x] Shift+symbol correct mapping (linux_keycode_to_char with shift param)
- [x] composing/chinese_mode state tracking in Wayland adapter
- [x] English mode: all keys forward directly
- [x] Key repeat detection (keys_down HashSet), daemon only gets initial press
- [x] Ctrl/Alt immediate state update from Key events (fixes timing bug)
- [x] Shift tap detection (lone tap = mode toggle, held = modifier passthrough)
- [x] Sticky routing (forwarded_keys HashSet): repeat/release follow initial press routing
- [x] Ctrl+A / Ctrl+F key flood fixed
- [x] selkeys and space_is_index0 read from .cin file (fallback to toml)
- [x] ServerMessage::Config sent on Activate to sync adapter selkeys/space_is_index0
- [x] CandidateWindow: dynamic selkeys from daemon Config message
- [x] im-hukiime.c: handle Config message, shift tap detection, PgUp/PgDn
- [x] systemd user service auto-start (hukiimed + hukiime-wayland)
- [x] Default mode: English (default_chinese = false)
- [x] Page up/down for candidates > 10 (PgUp/PgDn, page offset on selkey)
- [x] Cursor rectangle: works automatically via zwp_input_popup_surface_v2
- [x] Qt6 IM module (QPlatformInputContext plugin)
- [x] Caps Lock fix (mods_locked in cur_mods for virtual keyboard)

### Completed ✓ (2026-09-12)
- [x] XIM server adapter (X11/XWayland/Wine) — `crates/xim-immodule/` 全新並列 C + libxcb-imdkit adapter，零改 daemon/ime-core/既有 adapter
  - [x] M1 PoC：XIM registration、IC lifecycle、event dispatch、commit "hi"、passthrough — E2E 驗證通過
  - [x] `im-hukiime-xim.c` v2（590 行）：routing 對齊 GTK3 `filter_keypress`、B36 socket 協議（reply-marker + push/None-sentinel 批次邊界）、Shift tap NUL 哨兵、Ctrl+Space toggle、Ctrl/Alt combo passthrough、`show_candidates` 目前只 log（候選視窗待補）
  - [x] Imdkit sync 協議完全確認：client 端對每一則 `SYNCHRONOUS` 訊息自動回 `sync_reply`（`clientprotocolhandler.c` 三處 auto-ack），`use_sync_mode=true`/`use_sync_event=false`，`client->sync` 只在 IM→client passthrough forward 時被設——無死鎖風險、pump X 事件即過
  - [x] `test_xim_client.c`（程式化 E2E 測試 client，不需 xdotool/GUI）：5 個 scenario（S1 Ctrl+C→forward、S2 Shift tap→press forward+release NUL、S3 h→commit/preedit、S4 Ctrl+Space→consumed、S5 h→complementary path）；用 `imdkit` client 庫（`-lxcb-imdkit`）+ `xcb_create_nested_list` 建 IC + set_ic_focus；pump `xcb_poll_for_event`+`xcb_xim_filter_event` 讓 auto-ack 回流
  - [x] Makefile 加 `test_xim_client` target + `all`（`make` 一次編出兩支 binary）
  - [x] **E2E 實測通過**（2026-09-12）：S1 forward、S2 press forward+release consumed、S3 preedit 鳥、S4 consumed（daemon flushed composing buffer as Commit）、S5 commit h——两条路（ZH preedit / EN commit）都走通
    - **client 端三坑**：(1) `xcb_xim_open` 是 async，open 協定三步 reply（OPEN → ENCODING → EXTENSION）要靠本端 pump `xcb_poll_for_event` + `xcb_xim_filter_event` 推進 imdkit 的 `open_state` 到 `XIM_OPEN_DONE`；create_ic retry loop 每次 pump 一輪再試、`sent==false` 不 break (2) `xcb_xim_create_ic` 的 reply callback **不可傳 NULL**（imdkit 收到 CREATE_IC_REPLY 時若 `callback.create_ic==NULL` 就不通知 client，`g_ic` 永遠不設） (3) daemon 在 `SetChineseMode` 時會把 composing buffer flush 成 `Commit`（server.rs:461-463）——S4 按 Ctrl+Space 前 S3 有 preedit 殘留，client 會收到 `R_COMMIT` 而非 `R_NONE`；S4 assertion 改接受 `R_COMMIT` 為合法
  - [x] **CJK 亂碼修復**（2026-09-12）：XIM commit 走 byte-level 協定、`xcb_im_commit_string`（imdkit）不代轉碼；X11 client（xterm/Wine）預設 COMPOUND_TEXT，裸送 UTF-8 被當單字元解 → 中文全糊。修法：adapter 宣告 `{UTF8_STRING, COMPOUND_TEXT}`，收 `XCB_XIM_ENCODING_NEGOTIATION` 記 client 選的 encoding（`g_chosen_im_enc`），`wire_encode()` 送 commit/preedit 前依協商結果轉（UTF8 直送／CT 用 `xcb_utf8_to_compound_text`／XLC 失敗回退裸 UTF-8）；`main()` 加 `xcb_compound_text_init()`。GTK3/Qt6/Wayland 全程 straight UTF-8 無此 bug（XIM 路徑專屬）。xterm 實測 CJK 正常
  - [x] **編輯鍵（BS/Space/Del/Tab）routing 調查**（2026-09-12）：回報「打中文字時按 BS/Space/Del/Tab 亂刪」→ 追 server log 證實這些鍵全 `forward()` 回 app（`composing=false`、字碼已 commit），非送進 daemon。這是正確行為：commit 之後即歸 app 端編輯（BS 退字／Space 插空格／Del 刪字／Tab 插 tab），hukiime 不介入。**次日結論**：使用者確認「app 正常編輯即可」（= forward 給 app 正確），見下條 E2E 驗證
  - [x] **編輯鍵 idle forward E2E 驗證**（2026-09-13）：使用者結論「app 正常編輯即可」（forward 給 app 正確、不需退整字）。`test_xim_client.c` 加 `editing_key_scenarios()`：先按 ESC（daemon `key=='\x1b'` → `engine.reset()` → `Reset`，清 composing）再驗 BS(22)/Space(65)/Del(119)/Tab(23)，每鍵 assert press+release 各 1 筆 forward（共 2）；4 鍵全 2 forwards 通過。關鍵踩坑：BS press 曾在緊接 S5（留下 composing='h'）後測出「只 1 筆」——是**測試序**問題非 adapter bug：composing=true 時 BS 按設計進 daemon 清 composing，加 ESC reset 到 idle 後 4 鍵全正常。另加 `setvbuf(stdout,_IOLBF)` 修 stdout 全緩衝導致 stderr（forward 計數）跑到 stdout（scenario 標題）前面、輸出亂序
  - [ ] 候選視窗（Wayland popup 風格，X11 app 顯示；`show_candidates` 目前只 log）
  - 技術計畫：`docs/xim-impl-plan.md`（M1 function 對照表 + 風險 R1–R10）；決策：採 fcitx5 5.1.21 `src/frontend/xim/` 藍圖、**不用** gcin 私有 wire、XIM 端放棄 solo-shift（push 模型物理收不到）、只支援 Ctrl+Space

### Completed ✓ (2026-05-11)
- [x] Android IME (InputMethodService, no daemon/socket)
  - [x] Rust JNI bridge (`crates/hukiime-android`, cdylib)
  - [x] SetupActivity: user imports .cin + .toml (neither bundled due to licensing)
  - [x] DayiKeyboardView: OkidoKey-style canvas keyboard
    - Layout mirrors physical keyboard positions for selkeys
    - Chinese mode: large letter + radical hint (queried live from engine)
    - English mode: letters only; Shift (tap=one-shot, long-press=caps lock)
    - Tab key in both modes; haptic feedback
    - Keyboard height = 40% of screen height (responsive)
  - [x] CandidateBarView: paginated strip, swipe to change page, ◀/▶ + n/N indicator
  - [x] Page-aware selkey commit (page * 10 + relIdx, bypasses engine for page > 0)
  - [x] BS/Space fallthrough to input connection when engine is idle (no preedit)
- [x] Code cleanup: all comments/logs translated to English, dead code removed

### Completed ✓ (2026-05-12)
- [x] Android: physical keyboard support (compact UI, onKeyDown/onKeyUp, Ctrl+Space + Shift-tap toggle)
- [x] Android: Shift key (tap=one-shot, long-press=caps lock, shifted symbols bypass engine)
- [x] Android: IME name displayed on space bar (%tcname/%cname from .cin)
- [x] ime-core: auto_commit_single in Ambiguous state (space with single candidate auto-commits)
- [x] Ctrl+Space mode toggle: Wayland adapter (SetChineseMode), GTK3 module, Qt6 module
- [x] Android: physical keyboard (BT / scrcpy --keyboard=uhid) candidate display
  - `onEvaluateInputViewShown()` always returns true; compact keyboard (1 row) always shown
  - Samsung One UI 7 suppresses `onCreateCandidatesView` / `setCandidatesViewShown` — fixed by embedding candidates in the always-visible input view instead
  - Nav keys (arrows/Home/End/ForwardDel) forwarded directly to InputConnection when not composing
  - DPAD counter-rotation for landscape: ROTATION_90/270 mappings are swapped relative to what you'd expect — Android IC applies its own rotation so our mapping must be the inverse
- [x] Android: CandidateBarView physical keyboard mode — single row with [中/EN] button + IME name (chinese only) + candidates; [中/EN] tappable to toggle mode

### Completed ✓ (2026-05-13)
- [x] Android: landscape mode keyboard height increased from 35% to 58% of screen height, so keys are ~1.6× taller in landscape
- [x] ime-core: Ambiguous state now shows candidates immediately (was waiting for space)
  - `evaluate()` `(false, true)` case returns `ShowCandidates` instead of `UpdatePreedit`
  - `handle_ambiguous()`: space_is_index0 → space commits first candidate; selkeys select candidate (index out-of-range falls through to buffer extension, handles selkey/root conflict); root keys still extend buffer — (B25, 2026-08-30) selkeys now extend the buffer when a valid longer entry exists **before** selecting a candidate, so `=--` is typable; the selection-falls-through-to-extension wording above is superseded by B25's extension-first ordering
  - `ImeEngine` trait gains `preedit() -> String` method; `TableEngine::preedit()` renamed to `format_preedit()` internally
  - server.rs: removed redundant single-candidate auto-commit from `ShowCandidates` handler (engine already handles via `auto_commit_single`); also sends `Preedit` alongside `ShowCandidates` so desktop composing text stays visible
- [x] Android: `preedit()` JNI method added; `handleOutput(Candidates)` syncs preedit so Ambiguous state shows buffer keynames in composing region
- [x] Android: Backspace/Enter fixed for Ambiguous state with no preedit (now checks `eng.candidates().isEmpty()` instead of only `preeditText.isEmpty()`)

### Completed ✓ (2026-05-14)
- [x] None sentinel protocol: server always appends `{"type":"none"}` after each request's responses
  - All clients break immediately on sentinel instead of waiting for read timeout
  - Eliminates focus-switch double-press bug (GTK3 was blocking 400ms on focus_out + focus_in)
  - 5-second SO_RCVTIMEO kept as failsafe only (daemon crash detection)
  - GTK3 (`im-hukiime.c`), Wayland adapter (`lib.rs`), Qt6 module all updated
- [x] Wayland adapter: keyboard grab kept persistent across Deactivate/Activate cycles
  - Releasing grab on Deactivate created timing window where physical keys (e.g. F2) were dropped
  - Keys in same batch as Deactivate now forwarded via vk when `!state.active` instead of dropped
  - Grab created once on first `Done` event, never released; inactive → pass-through via vk
- [x] Windows portability: socket layer made cross-platform
  - `hukiime-socket`: `#[cfg(unix)]` UnixListener + `#[cfg(windows)]` TcpListener (port 51423)
  - `handle_client` made generic over `AsyncRead + AsyncWrite`
  - `libc` dependency moved to `[target.'cfg(unix)'.dependencies]`
  - `hukiime-cli`: `hukiime-wayland` dep moved to `[target.'cfg(unix)'.dependencies]`
- [x] Windows TSF skeleton (`crates/win-tsf`, branch `windows-dev`)
  - `lib.rs`: DLL entry points (`DllGetClassObject`, `DllCanUnloadNow`, `DllRegisterServer`, `DllUnregisterServer`), GUIDs
  - `class_factory.rs`: `IClassFactory` implementation
  - `text_service.rs`: `ITfTextInputProcessorEx + ITfKeyEventSink` skeleton; key routing, daemon calls
  - `socket.rs`: synchronous `DaemonClient` (TCP loopback, same None-sentinel protocol)
  - `registration.rs`: registry + `ITfInputProcessorProfiles` registration for zh-TW (LCID 0x0404)
  - Preedit (`ITfComposition`) and candidate window (Win32 popup) are TODO stubs

### Completed ✓ (2026-05-19)
- [x] System tray icon (SNI via zbus): Cairo-rendered "中"/"EN" 22×22 icon, polls GetStatus every 250ms
  - `crates/hukiime-tray/` + `~/.config/systemd/user/hukiime-tray.service`
  - Left-click: toggle zh/en (SetChineseMode); Right-click: cycle engines (NextEngine)
  - PNG icon support: looks for `~/.config/hukiime/icons/{stem}.png` then `~/Projects/hukiime/icons/{stem}.png`
  - Falls back to text-rendered icon if PNG not found
- [x] Multi-engine support
  - `~/.config/hukiime/engines.toml`: `[[engine]]` array with `cin`, `toml`, `icon` fields
  - `hukiimed` loads from `engines.toml` if it exists, else falls back to CLI args
  - `ClientMessage::NextEngine` / `GetEngines`; `ServerMessage::EngineChanged` / `EngineList`
  - `ServerMessage::Status` extended with `engine_index`, `ime_name`, `icon` (serde default = backwards compat)
  - `ServerState` refactored to `Vec<EngineSlot>` with `current: usize`
  - `SetChineseMode` now applies in all switching styles (fixes Ctrl+Space in Standalone mode)
- [x] Ctrl+Shift = cycle engines (Wayland adapter)
  - Detected in the `ctrl_held && is_shift_key` branch, before the generic `ctrl_held || alt_held` forward
  - On press: sends `NextEngine`; on release: absorbed (no tap event)
  - Limitation: Ctrl+Shift+T in Chinese mode loses Shift (sends Ctrl+T to app) — accepted trade-off
- [x] `hukiime-ctl` CLI tool (add / list / remove engines)
  - `add <cin> [toml]`: toml is optional — omit to use built-in defaults; appends to `~/.config/hukiime/engines.toml`, auto-detects icon from `icons_dirs()`
  - `add --portal`: uses zenity GUI file picker; toml pick is cancellable (cancel = no toml)
  - `list`: reads engines.toml, prints index/path/icon
  - `remove <n>`: removes entry n from engines.toml
- [x] `EngineEntry.toml` is `Option<PathBuf>` — engines.toml `toml` field optional; `hukiimed` uses empty string → default SidecarConfig when absent

### Completed ✓ (2026-05-20)
- [x] Ctrl+Space popup and tray update fixed
  - Root cause: `ClientMessage::SetChineseMode(bool)` (newtype variant) could NOT be serialized by serde
    internally-tagged enum — `serde_json::to_string()` returned Err, silently dropped, daemon never received it
  - Fix: changed to `SetChineseMode { chinese: bool }` (struct variant) so serde produces valid JSON
  - Mode popup now deferred (`pending_popup: Option<String>`) and shown after Ctrl is released,
    because `zwp_input_popup_surface_v2` uses the text input cursor rectangle which is unreliable while Ctrl held
  - ModePopup::show() always destroy-recreates surface to force compositor to reposition

### Completed ✓ (2026-08-29)
- [x] Shift+text/digit/symbol: Shift+printable key commits the shifted literal even mid-composition / with candidates open (e.g. Shift+[ → `{`, Shift+A → `A`), clearing the in-progress buffer — standard gcin/xcin/PIME convention (not PIME-specific)
  - Daemon side: `server.rs` Chinese-mode branch checks `modifiers.shift && !key.is_ascii_control() && !key.is_whitespace()` first, before candidate/selkey handling (whitespace stays in the control-key path)
  - `switching.rs` `is_shift_only()` now checks `is_ascii_control()` instead of exact `'\x00'` match (printable chars never count as a lone-Shift toggle even with shift modifier); `switching.rs` unit test for Shift+A no longer toggles
  - Adapters keep sending shifted symbols with `modifiers.shift: true` on the daemon path (GTK3 `im-hukiime.c` + Qt6 `hukiime_input_context.cpp` already did); Wayland adapter now carries `effective_shift` in the daemon-bound KeyEvent (was hardcoded `shift: false`)

### Completed ✓ (2026-08-30)
- [x] **B25**: `=--` untypeable — Ambiguous selkeys were selection-first, the inverse of B4's Composing (extension-first). `=-` (10 candidates: `─└┴┘├│┤┌┬┐`) is Ambiguous (it also has the longer entry `=--`); pressing `-` again (selkey 3, `space_is_index0` → abs 4, in range) selected the 5th `=-` candidate (┤) and committed, never extending. Root cause: `handle_ambiguous()` tested selkey-selection **before** buffer-extension, while `handle_composing()` (B4) tests it **after** — inconsistent between the two states.
  - Fix (ime-core): reorder the `handle_ambiguous()` selkey branch to **extension-first** — extend if `is_valid_prefix(buffer + key)`, else select an in-range candidate, else swallow (buffer preserved, never Reset). Parity with B4 now holds across Composing / Ambiguous / CandidateOpen.
  - Why `=-` itself still worked: `=` has one candidate `區`, so `-` (abs 4) was out of range and fell through to extension; only once the buffer was `=-` (10 candidates) did `-` land in range and the bug surface.
  - ime-core tests 22/22 (adds 2 B25 cases: `=-`+`-` now extends, `=-`+`'` still selects); full workspace build + tests green
- [x] **B24**: Extend-mode (`=`-led buffer) selkeys selected no candidates — `=1` → `[１,Ⅰ,〡,①,⑴,⒈,ⅰ]` then `'`/`[`/`]`/`-`/`\"` (and every `=`+digit variant like `=2`,`=3`,`=8`) returned **Reset and cleared the buffer**. Root cause: `TableEngine` had `!self.in_extend_mode()` gates in `handle_ambiguous()`/`handle_composing()` that forbade selkey selection when the buffer led with `mode_key`, then swallowed the key → `do_reset()`. `CandidateOpen` had no such gate (why `=11`+`'` worked but `=1`+`'` didn't — inconsistent).
  - Fix (ime-core): removed both gates and the now-dead `in_extend_mode()`; selkey now selects whenever index is in range (all states); out-of-range selkey extends the buffer only if `is_valid_prefix` (B4 parity) else swallowed with buffer preserved — never Reset (was: `=1{` cleared buffer, now: buffer kept)
  - Acceptable trade-off: `=``'` now commits 區 (selkey index 0) instead of resetting; `=--`+`'` commits ＿ (dayi3 table has no `=x{`/`=x}`/`=x_`-third-key entries, so no real entries sacrificed)
  - ime-core tests 20/20 pass (18 prior + 2 new B24); full workspace build + tests green
- [x] **B17**: Android JNI double-free fixed
  - Rust side (`hukiime-android`): `FREED: LazyLock<Mutex<HashSet<usize>>>` records freed pointers → `destroy` idempotent (double-free safe)
  - Kotlin side: `RustEngine` implements `AutoCloseable`; `Cleaner.create().register(this) { cleanerHolder.clean() }` with **holder pattern** (action captures `CleanerHolder(ptr)`, never `this`); `close()` = idempotent `cleanable.clean()`
  - JNI release moved to **static** `companion object` external `destroyNative` (nested class can't reach private instance externals) — Rust fn renamed to `Java_com_hukiime_ime_RustEngine_destroyNative`
- [x] **B23**: Android multi-ABI + `loadLibrary` guard
  - jniLibs now ships arm64-v8a, armeabi-v7a, **x86_64** (emulator); all minSdk 21, consistent with app minSdk 26
  - `System.loadLibrary` wrapped in try/catch (fail deferred to first JNI call); `HukiimeIME.tryLoadEngine()` catches via `rustEngineOrNull()` → engine stays null, keyboard shows "not ready" hint, no crash in `onCreate`
- [x] **B18**: Android auto-import fix
  - `HukiimeIME.tryLoadEngine()` now reads `input.cin`/`input.toml` from `getExternalFilesDir(null)` (app external files dir) when the internal copy is absent
  - Per-app external dir needs no storage permission and is not affected by scoped storage, so it keeps working where legacy `/sdcard` auto-import died (API 33+); Android TV still `adb push`-able
  - Dropped the now-unused `READ_EXTERNAL_STORAGE` permission from the manifest

### Completed ✓ (2026-08-31, 2)
- [x] **B26**: Android `=-` (physical keyboard) completely broken — with candidates open, `handleKey` intercepted every selkey as a page-aware commit pick before the key ever reached the engine. `=` (Ambiguous, 1 candidate `區`) + `-` (selkey index 3 → abs 4) → out-of-range → `handleCandidateSelect` no-ops → key swallowed; `=-` unreachable (touch path affected too). Root cause: the adapter's selection interception had **no extension check** — the daemon's B4/B25 parity was engine-side only, and the Kotlin layer bypassed the engine.
  - Fix (ime-core): `ImeEngine::can_extend(key)` — buffer-only, stateless, mirrors the `is_valid_prefix` checks in `handle_composing`/`handle_ambiguous`; `TableEngine` impl + trait doc.
  - Fix (Kotlin): `handleKey` intercept condition is now `candidates.isNotEmpty() && !eng.canExtend(key)` — any key that continues a valid entry goes to the engine (extension wins over selection); JNI `canExtend` + `RustEngine.canExtend()`
  - ime-core tests 24/24 (adds 2 `can_extend` cases: Ambiguous + Composing); full workspace build + tests green
- [x] **B27**: Android page>0 selkey/root hijacked by candidate commit — same root cause and same fix as B26: at page>0 `abs = page*10+idx` is always in range, so the old interception committed the wrong (stale-page) candidate (B3-class bug) and blocked starting a new sequence. The `canExtend` guard now lets any extendable key reach the engine in every state; only true selection picks commit.

### Completed ✓ (2026-08-31, 3)
- [x] **Android hot reload**: `.cin`/`.toml` changes now take effect on the next focus without restarting the IME
  - Rust (`hukiime-android`): extracted `parse_engine()` shared by `create` + new `Java_..._rebuild()` native — replaces the engine in place; on parse failure returns 0 and leaves the old engine untouched
  - Kotlin (`HukiimeIME`): `tryDetectReload()` on `onStartInput` — mtime fast-check (skip if unchanged, no file read), then content-diff, then `eng.rebuild()`; on success refreshes keyLabels/imeName/chineseMode; on failure keeps the previous table. Tracks `loadedCin`/`loadedToml` + their `lastModified`
  - `RustEngine`: new `rebuild(cin, toml): Boolean` external + companion `rebuildNative`
   - Tests: 2 unit tests in `hukiime-android` (cin overrides applied + engine commits; malformed chardef rejected); ime-core/workspace green; Kotlin compileDebugKotlin + buildRustLibs (3 ABI) green

### Completed ✓ (2026-09-01, 2)
- [x] **B31**: Android 觸控鍵盤「1/2 符號頁」原本會自動把 `chinese_mode` 切成英文（`symAutoSwitchedToEn`），導致符號頁上的 `=`（Dayi 擴充鍵）被當成英文直接 commit，無法進入 engine 的 extend 邏輯
  - Fix (Kotlin): `DayiKeyboardView.kt` 移除 `symAutoSwitchedToEn` 欄位 + KEY_SYM 的 mode-toggle 邏輯；改為純 `symPage = !symPage` 切換
  - 效果：中文模式按 1/2 → 進符號頁且 `chinese_mode` 不變；符號頁按 `=` → 進 engine extend（候選 區 ′ ”…）；符號頁按 `!` `@` 等 shifted 符號 → 直接 commit（`shiftedSymbols` 路徑不變）
  - 實體鍵盤不受影響（原本就正常）

### Completed ✓ (2026-09-01)
- [x] **B28**: `hukiimed` hot reload — editing `engines.toml` or any referenced `.cin`/`.toml` now live-reloads **without restarting the daemon**, replacing the old "restart required" Known Issue #3
  - `hukiime-socket::ServerState` became hot-reloadable: engine bank sits in an `RwLock<Option<Vec<EngineSlot>>>` with a monotonically-bumping `AtomicU64` version; `install(slots)` swaps the bank atomically (readers always see a complete set), `snapshot()`/`defaults()` give per-client copies
  - `ClientState` owns `last_version`; on each read-loop iteration (the 500 ms `RELOAD_POLL`) it calls `reload()` — a version compare that, if behind, rebuilds every engine fresh from the new bank, **preserves this client's zh/en mode + engine index** (clamped), and surfaces any leftover buffer as a `Commit` (mirrors `NextEngine`). The server then pushes `Commit` (if buffer) + `EngineChanged` + `Config` and keeps serving with no client request. `switching.rs` gained `set_config()` to resync the per-client `SwitchingConfig`
  - `hukiimed.rs` spawns a `watch_config` polling task (1 s) that fingerprints every watched file (`engines.toml` + each `EngineEntry.cin`/`.toml`, or the CLI-args `.cin`/`.toml` in legacy mode) via `fs::metadata().modified()` + len; on any change re-runs `load_slots()` and `install()`s on success. A failed rebuild **never drops the working bank** — the error is logged and the old set keeps serving until the next successful reload (absorbs half-written files). Zero new dependencies (pure polling, cross-platform, consistent with the existing 500 ms client-poll idiom)
  - `hukiime-socket::socket_path()` honors an optional `HUKIIME_SOCKET` env override (empty = production per-uid `run/user` path); enables running a second daemon on an isolated socket for testing
  - Adapters are drop-in safe: Wayland already handles the `engine_changed`/`config`/`commit` pushes; GTK3/Qt6 break on the `None` sentinel and ignore unknown types
  - Verified: workspace build + `cargo test` all green (3 new server.rs tests incl. `reload_resyncs_client_preserving_mode_and_buffer`); live isolated-daemon test — connected client pressed `a` on the OLD table (→ preedit), host rewrote the `.cin`, client received `commit a` + `engine_changed 二版` + `config 二版` **without disconnecting**, then `a` on the NEW table returned candidate behavior; reload fired exactly once. clippy clean on changed files
- [x] **B29**: Chinese mode, after a word with ≥11 candidates is paged to page 2, pressing `=` then a letter/digit/symbol produced **no** `=X` extension — the `=` key was swallowed. Shared engine bug: it affects **both** the Android IME (via JNI) and the desktop daemon.
  - Root cause: `handle_ambiguous` (ime-core) treated the mode key (`=`) as a generic "push to buffer + evaluate". For a prior word (e.g. `x`, 12 candidates, so **Ambiguous**), `=` is **not** a selkey and `can_extend('=')` is false, so the Android B26 guard did **not** protect it — it fell through to the engine, which pushed `=` onto the buffer → `x=` is not a valid entry → `evaluate()` → `do_reset()` → key lost, and the follow-on `a` never formed `=a`. `handle_candidate_open` already had a mode-key implicit-selection branch (commit candidate 0 + start a new `=` buffer), but `handle_ambiguous` lacked it.
  - Fix (ime-core): added a mode-key implicit-selection branch to `handle_ambiguous`, placed before the selkey branch (after the space/enter checks): `if is_mode_key(key) && !candidates.is_empty() { commit candidates[0], reset_silent, buffer.push(key), Composing, evaluate → CommitAndCompose }` — mirrors `handle_candidate_open`.
  - Why this is correct and not a regression: `=` is a root that opens a new extended word, never a continuation of the current word, so implicit-select-then-compose is the gcin/xcin convention; it only fires when `candidates` is non-empty (an Ambiguous word), so a bare `=` from Idle/Composing is untouched.
  - Verified: `cargo test -p ime-core` 25/25 (1 new test `test_ambiguous_mode_key_implicit_selection` — `x` (≥11 cands) then `=` returns `CommitAndCompose` with the first candidate and buffer `['=']`); workspace `cargo build` + `cargo test` green; clippy clean on the changed branch (the one remaining `collapsible_if` warning is in `handle_candidate_open`, pre-existing)
- [x] **B30**: `==` / `===` candidate windows only ever show `區` — pressing `=` again from an Ambiguous `=` committed 區 (B29's implicit-selection) instead of extending the same word to `==` (10 cands: ┼ ＝… × ÷) / `===` (10 cands: η θ…). Shared engine bug (Android + desktop).
  - Root cause: B29's mode-key branch in `handle_ambiguous` fired on `is_mode_key && !candidates.is_empty()` with **no extension check**, so typing `=` `=` hit the new-word path (commit 區, restart `=`) instead of the buffer-push path (`==`).
  - Fix (ime-core): B29 guard gains `&& !self.can_extend(key)` — only implicit-select-then-compose when the mode key is NOT a valid continuation of the current buffer; otherwise it falls through to the normal buffer-push and extends. `handle_candidate_open` left untouched (in CandidateOpen `can_extend` is always false, so a guard there would be a no-op).
   - Verified: `cargo test -p ime-core` 26/26 (1 new test `test_mode_key_extends_same_word` — `=`→`==`→`===` each shows 10 real candidates, not 區); workspace green; clippy clean (only pre-existing `collapsible_if` remains)

### Completed ✓ (2026-09-16)
- [x] **B37**: Tray flashes the red "?" disconnected icon at boot — the system-tray host (waybar) fetches `icon_pixmap` the instant the SNI item registers, and at that moment `hukiime-tray`'s shared state was still the initial `connected:false`, so the **first visible frame was always** the red "?" (the only place that glyph is drawn, `render_text_icon(false,false)`); it only flipped to 中/EN after the poll loop's first 250 ms tick. Compounded by the daemon socket not existing until `load_slots()` finished parsing the `.cin`/`.toml` tables (`Type=simple` only guarantees the process started, not that the socket was bound).
  - **Fix 1 (tray, `crates/hukiime-tray/src/main.rs`)**: `main()` now runs a **bounded pre-registration** `query_status()` retry loop (8 × 250 ms) *before* registering with the SNI watcher — reads the daemon's real state into `state` first, so the first icon waybar fetches already reflects the daemon (中/EN). A genuine daemon-down keeps the "?" (the intended "not connected" warning) and the poll loop below still recovers it later. Extracted a `disconnected_state()` helper shared by the initial value and the poll-failure path (no more duplicated struct literal).
  - **Fix 3 (daemon, `hukiime-socket/src/server.rs` + `hukiime-cli/src/bin/hukiimed.rs`)**: `ServerState::new_empty()` starts with **no engine bank** but a live socket. `hukiimed` `main()` now: `new_empty()` → `early_bind()` (unix `UnixListener` / windows `TcpListener`) binds the socket **the instant the daemon starts** → `tokio::task::spawn_blocking(load_slots)` → `install()`. Clients that connect during the brief parse now queue on the listener and get a benign reply instead of `ECONNREFUSED`; the wayland adapter re-sends on the next focus / the tray re-polls, so it self-heals the moment `install()` lands the bank (< 1 s). `spawn_blocking` is **required**: `#[tokio::main]` is current-thread, so a blocking parse run directly on the async task would stall the runtime and the socket would never come up first.
  - **Safety for the bind-then-load window**: `run_server()` (both `cfg` variants) now receives the **pre-bound listener** instead of binding itself. `process_message()` gained an **empty-bank guard** at the top: `if state.slots.is_empty() { return vec![ServerMessage::None]; }` — covers *any* message (incl. `GetStatus`, which would otherwise index `slots[cur]` and panic) with no desync; the normal reply path (`send_batch(…, is_reply=true)`) still wraps it as `{"type":"reply"}` + `{"type":"none"}`, so the B36 batch invariant holds.
  - **Verified**: `cargo build --workspace` + `cargo test --workspace` green (ime-core 26, hukiime-socket 10, tray 1, sidecar 2, cli 9); release built, installed to `/usr/bin/`, `hukiimed`+`hukiime-tray` restarted — first boot frame is now the correct 中/EN, no "?" flash (full reboot re-check recommended to confirm the original open-boot race is gone).
  - **Files**: `crates/hukiime-socket/src/server.rs` (new_empty, run_server, process_message guard); `crates/hukiime-cli/src/bin/hukiimed.rs` (main + early_bind); `crates/hukiime-tray/src/main.rs` (pre-registration query + disconnected_state); docs: this entry + `docs/STATUS.md` B37 row.

### Completed ✓ (2026-09-02, 2)
- [x] **B35**: 中文模式被「tray 切」回來後打不出中文 — 三個根因疊加：
  - **(a) 模式本是 per-client（B20 的舊設計）**：tray 是獨立連線，它 `SetChineseMode` 只翻自己那份 `ClientState.switching.chinese_mode`，**對正在打字的 adapter 連線根本沒作用**。「tray 切回中文」從頭就不是跨 client 的。
  - **(b) 雙送（daemon）**：模式共享化後，`set_chinese_mode()` 在 watch 上 publish 一次、`process_message` 的 responses 又帶一份 `ModeChanged`，同一 flip 送兩次 `[ModeChanged, None]`。客戶端 `send()` 一律「讀到第一個 None 就 break」→ 第一份當回應、第二份滯留在 socket buffer → 下一封 `send()` 讀到上一封的殘留 → **永久 off-by-one 協議錯位**（之後每封請求都錯位一格）。
  - **(c) 跨 client push 沒人讀（adapter）**：daemon 往 adapter 那條長連線主動推 `[ModeChanged, None]`；但主迴圈的 `libc::poll` 只 watch Wayland `connection_fd`、**不看 daemon socket fd** → push 堆在 unread 區 → `state.chinese_mode` 永不更新、鍵全走 vk（英文）。
  - **設計變更**：zh/en 模式改為**全域共享**（單 IME 狀態，fcitx/ibus 慣例；與 tray 的「一個 IME 一個模式」語意一致）——`ServerState.chinese_mode: AtomicBool` + `mode_tx: watch::Sender<bool>`（`set_chinese_mode()` 僅在實際翻轉時 publish，B10 no-op 不發）+ `subscribe_mode()`。這**反轉**了 B20 的 per-client mode（B20 調查段的「out of scope：per-client chinese_mode global sync」已於此實現）；buffer/候選/分頁/引擎 index 仍 per-client。
  - Fix (daemon, `hukiime-socket/src/server.rs`): `SwitchingManager` 結構體移除 → `switching.rs` 改純函數 `detect_switch(msg, config, current) -> Option<bool>`（`ClientState` 不再持 `switching` 欄位）；`handle_client` 改 `tokio::select! { biased; _ = mode_rx.changed() => push [ModeChanged]; line = timeout(RELOAD_POLL, next_line) => ... }`，讓「其他 client 的 flip」能主動推給本連線；line-read 分支在 `process_message` 前後記 `prev_mode`/`carried_mode`（在 `send_batch` 移位前算），`send_batch` 後若「共享模式被翻轉 **且** 本封已帶 `ModeChanged`」→ `mode_rx.borrow_and_update()` 吃掉那次觸發（**否則** select! 那支會再送第二份 → 根因 (b)）。`Deactivate-FW` 靠的就是這條 push（responses 只有 `Reset`），故**不能**見翻轉就盲吃。
  - Fix (adapter, `hukiime-wayland/src/lib.rs`): `SocketClient::reader_fd()`（fd for poll）/ `read_until_sentinel()`（讀剛好一個 `None`-terminated batch，從 `send` 抽出）/ `drain_pushes()`（`poll(fd,0)` 門控＋讀完整 batch，空 batch → break 防 POLLHUP 空轉）；`ImeState::apply_response()` 抽出回應 match（`ModeChanged` 去重 `chinese != self.chinese_mode`）；主迴圈改同時 poll `[Wayland fd, daemon socket fd]`（無 socket 時 fd=-1，POSIX poll 忽略之），sock POLLIN → `drain_pushes`＋`apply_response`（**第二次 dispatch 前**，狀態先更新再處理 pending Wayland 事件）。
  - 協議不變式：每 batch 以 `{"type":"none"}\n` 結尾、`read_until_sentinel` 讀剛好一份 → (b)(c) 都守同一不變式。
  - 測試：`switching.rs` 4 個改寫為 `detect_switch` 純函數；`b20_mode_is_per_client` **翻轉**為 `b20_mode_is_shared`（b 切中文 → a 也變，反之亦然——單 IME 語意）；`reload_preserves_mode_and_commits_leftover_buffer` 改用 shared。ime-core 26 / switching 4 / sidecar 2 / tray 1 / cli 全綠
  - 驗證：workspace `cargo build` + `cargo test` 全綠；release 構建＋安裝＋重啟 service 後實測 OK（tray 翻模式 → 打字端即時切、無 desync）
  - 副作用：GTK3 / Qt6 adapter 也用「讀到第一個 None 就斷批」的 `send()`，所以 (b) 的雙送對它們**潛在地**也是風險（同一長連線、同一 flip 雙送 batch → 下一次 `send()` 讀到的第一行其實是上次的 push，不是本封回應）；GTK3 因 focus_out 即斷 socket（殘留批被丟）、Qt6 的長連線在實際使用中翻模式通常由自身觸發，風險較低但非免疫。本 fix 在 daemon 端修 (b) 一併消除三份 adapter 的隱患；(c) 的「收不到跨 client push」症狀只在 Wayland adapter 可感（GTK3/Qt6 靠自身 request-response 拿 ModeChanged）

### Completed ✓ (2026-09-02, 3)
- [x] **B36**: 每按一鍵回應都「遲一鍵」（push queue 在 reply 前面被誤當作 reply，永久 off-by-one 協議錯位）— 這是 B35 副作用段提到的根因 (b) 的**正式解法**。B35 在 daemon 端把雙送壓掉、緩解了症狀，但「push batch 跟 reply batch 長得一模一樣（都是 `[..., none]`）」這個結構性問題還在 —— 任何主動 push（tray 翻 shared mode、hot reload、Deactivate-FW）只要恰好排在某 client 的 reply 前面被它讀到，就會被當成該 client 的回應、真正的 reply 變成下一封的殘留 → 每封都錯位一格。
  - **設計變更**：協議層引入 **reply marker**（協議級、結構化區分 push / reply，取代「靠第一行內容猜」的脆弱慣例）——`ServerMessage` 新增 `Reply` unit variant（序列化為 `{"type":"reply"}`）。每份 server→client 傳輸都是 **batch**（結尾 `{"type":"none"}` sentinel）：
    - **Reply batch**（某 request 的回應）：首行 `{"type":"reply"}` → payload → `none`
    - **Push batch**（server 主動）：無 `reply` 首行，首行 payload → `none`
    - Client 一律「讀整 batch」，遇到 push（無 marker）先 apply、**繼續等**，直到讀到 reply（首行 marker）才停。push 永遠不可能被誤認為 reply。
  - Fix (daemon `hukiime-socket/src/server.rs`): `send_batch(writer, msgs, is_reply)` —— `is_reply=true` 時先寫 `{"type":"reply"}`、payload 濾掉 `None`/`Reply`、結尾 `{"type":"none"}`。4 個 call site 分類：reload push→`false`、mode push→`false`、parse-error→`true`、正常 reply→`true`。
  - Fix (adapter Wayland `hukiime-wayland/src/lib.rs`): `read_line`/`read_first_line`/`read_body`/`read_batch`/`read_reply`（`send()` 改調 `read_reply()`，loop 直到 `Reply`-led batch）；`drain_pushes()` 改走 `read_batch`（push 第一行必為 payload）；`apply_response` match 加 `Reply` 分支。
  - Fix (GTK3 `gtk-immodule/im-hukiime.c`): 新增 `read_and_apply_reply()` —— batch-aware，首行判 `reply`，push apply、reply 才 stop；`send_message` 讀取段改成呼叫它。
  - Fix (Qt6 `qt-immodule/hukiime_input_context.cpp`): `readOneBatch(bool *is_reply)` —— `is_reply` 依**首行**（非首個 recv chunk；避免 marker 被拆兩段 recv 時誤分類）判斷；`sendMessage` loop `readOneBatch` 直到 reply 或 EOF（guard 8）；移除 dead `socketHasData()`（舊 drain-until-empty 不夠：`socketHasData()` 在 reply 尚未入 buffer 時回 false → 下一鍵讀到上一鍵殘留，仍是同一 off-by-1；改 marker「block 直到 reply」才根治）。
  - `hukiime-tray` / `hukiime-test` 驗證相容、無需改（`Reply` 能正常 deserial、不觸 `None` break）。
  - 測試：`hukiime-socket` 2 個 wire-format test（`reply_batch_wires_as_reply_marker_first` + `push_batch_wires_without_reply_marker`，用 `tokio::io::duplex` 連對 socket 對，byte-level 斷言 marker/payload/sentinel 順序）。
  - 驗證：workspace `cargo build` + `cargo test` 全綠（hukiime-socket 10 tests）；`gcc -Wall -Wextra`（GTK3）+ `cmake --build`（Qt6）無警告；clippy 無新警告。需 `make && sudo install`（GTK3）+ Qt6 .so 重新安裝 + 重啟 service 後實測。
  - 文件：AGENTS.md「Batch wire format」+ `ServerMessage::Reply`；`docs/STATUS.md` B36 行。

### Completed ✓ (2026-09-02)
- [x] **B34**: GTK3 候選視窗 — 單行 `GtkLabel`（10 候選擠一行）→ **直向候選列表**，與 Qt6 (B33) / Wayland 對齊
  - `im-hukiime.c`：全局改 `g_candidate_list`（`GtkBox` vertical）；`candidate_window_add_row()` 每候選一列「selkey 標籤 + 候選字」（`space_is_index0` 時首槽 ␣）；`candidate_window_show(cands[], n, selkeys, space_is_index0, cursor…)` 每次 clear+重建
  - `handle_response` 的 `show_candidates` 改為收集 raw 候選 `gchar **[10]`（標籤邏輯移到 view 端），不再拼成單行字串
  - `set_cursor_location` 抽出共用 `candidate_window_position()`——定位算式原本重覆在 show + set_cursor_location 兩處（各一組 monitor_geo + clamp + move），現統一
  - 游標定位、monitor clamp、越界翻上維持原樣（GTK3 原本就跟隨游標，本次只改版面為直列表）
  - 驗證：`gcc -Wall -Wextra` 編譯無警告；`cargo build` + `cargo test`（9+1+2+7+26+2）全綠；需 `make && sudo install` + immodules cache 更新後實測

### Completed ✓ (2026-09-01, 5)
- [x] **B33**: Qt6 候選視窗 — 單行 QLabel 固定螢幕下方中央 → **直向候選列表 + 跟隨游標定位**
  - `showCandidates(const QStringList &candidates)` — 每候選一列 `QFrame`（selkey 標籤 + 候選字）；slot 顯示仍遵守 `space_is_index0`（slot 0 = ␣）；深底淺字、圓角、`Qt::Popup`
  - 跟隨游標：`cursorAnchorGlobal()` 呼叫 `QWidget::inputMethodQuery(Qt::ImCursorRectangle)`（public virtual，`QLineEdit`/`QTextEdit` 等均覆寫回傳真實游標矩形、widget 座標系）後 `mapToGlobal`；無 widget 時 fallback 主螢幕中央下方；視窗優先在游標下方、越界翻上、clamp 到 `availableGeometry`
  - 踩坑：初版用 `mapToGlobal(0, height)` 錨在 widget 左下角 → 候選永遠落在**行首**而不跟游標（Wayland 路徑正常，因 compositor 用 `set_cursor_rectangle` 定位）；改 `inputMethodQuery` 後修正
  - `handleResponse` 的 show_candidates 解析改為收集 raw 候選 `QStringList`（標籤邏輯移到 view 端）；視窗每次更新重建 layout
  - 驗證：`cmake --build build` 綠；`QT_IM_MODULE=hukiime QT_PLUGIN_PATH=<dir>/platforminputcontexts 結構` + 最小 Qt6 線編輯 app 實測直向列表 + 游標定位正確（qterminal 同路徑）
  - Pitfall（實測踩過）：`QT_PLUGIN_PATH` 要指到「包含 `platforminputcontexts/` 子目錄」的上層目錄（Qt plugin 搜尋路徑是 `QT_PLUGIN_PATH + /platforminputcontexts/`），直接指平鋪目錄會**靜默**落回系統目錄的舊 .so

### Completed ✓ (2026-09-01, 3)
- [x] **B32**: Qt6 實體鍵盤 Shift 偵測 — 修正兩件事：(1) Known Issue #5「聚焦後第一次 Shift 不切 mode」；(2) combo 誤觸發（按住 Shift 連按字母再放開，release 被誤判成「單獨 Shift」而多切一次 mode）
  - Root cause (1): 原邏輯依賴 Shift **release** 事件抵達才送 NUL sentinel；Qt 聚焦後第一下 Shift 的 release 事件常不到達（或 `m_shift_pending` 未在 press 時正確設定），故 toggle 失效，需先按任意鍵初始化 IM 才恢復
  - Root cause (2): combo（Shift+A×N）途中只清 `m_shift_armed` 但 `m_tap_pending` 未重置，Shift release 時條件仍成立 → 誤送 sentinel
  - Fix (crate `qt-immodule`，純 C++，不動 daemon/engine): `HukiimeInputContext` 引入 `QTimer *m_shift_timer`（350ms single-shot）+ 兩 flag：`m_tap_pending`（Shift 已 press、等待 release）與 `m_sent_after_arm`（arm 後有任何非 Shift 鍵 press 過）
    - **Press**：`m_tap_pending=true`、`m_sent_after_arm=false`、`timer.start(350)`
    - **任一非 Shift 鍵 press**（且尚在 `m_tap_pending`）：`m_sent_after_arm=true`、`timer.stop()` → 判為 combo，之後 release 不送
    - **Release**：一律清 `m_tap_pending`；僅當 `!m_sent_after_arm`（真·單獨 tap）才 `send_shift_sentinel()`
    - **Timer 到期**（release 沒到、且從未按過其他鍵）：fallback 送出 — 解決「第一下 Shift release 被丟」的 Known Issue #5
    - 冪等保證：release 路徑與 timer 路徑共用 `m_tap_pending` 守門，不會雙送
  - 行為：單獨 tap Shift = 切 mode；Shift+A×N = 打出 A×N 且**不**切 mode；Ctrl/Alt+Shift = combo 不 toggle
  - Verified: `cmake --build build` 編譯綠；`grep -c` 確認新診斷字樣進入 .so；實測（qterminal，`QT_PLUGIN_PATH` 指向自建 .so）：`shift press (arm)` → `shift sentinel sent (mode toggle)`（單獨 tap 正常切），combo 路徑 `shift combo detected, cancel sentinel` + `shift combo release, no toggle`（不再誤切）；Rust workspace build + `cargo test` 47 tests 全綠
  - Note: 診斷用 `qDebug`（`[hukiime] shift …`）暫留於生產路徑，正式上線前可移除

### Pending Fixes (B 編號與 docs/STATUS.md 一致)

**High priority:**
- [x] **B1**: `server.rs` references `crate::PORT` but it was **not defined anywhere** — Windows build of `hukiime-socket` fails. Fixed: `pub const PORT: u16 = 51423;` in `hukiime-socket/src/lib.rs`
- [x] **B2**: `Deactivate`/`Activate`/mode-switch paths in `server.rs` never clear `all_candidates`/`candidate_page` (only `NextEngine` did) → paginating to page 2, losing + regaining focus, pressing selkey commits **stale candidates**. Fixed: `ServerState::reset_composition()` called on all three paths
- [x] **B3**: page>0 selkey out-of-range fell through to engine, whose `candidates` is the full list → commits wrong (page 0) candidate. Fixed: daemon returns `None` and swallows
- [x] **B4**: Composing state swallowed selkey unconditionally (`handle_composing`) — broke Dayi's `'` (selkey AND root 號) when prefix has no candidates yet but a longer prefix exists. Fixed: `is_valid_prefix` extension check before swallowing (reactivated `TrieNode::is_valid_prefix`); 16 ime-core tests pass
- [x] **B5**: **Qt6 inconsistency**: Ctrl+Space now sends `SetChineseMode` (was Shift-tap NUL sentinel); `handleResponse` has `mode_changed` branch; candidate display respects `space_is_index0`
- [x] **B6**: **Wayland adapter socket reconnect**: `SocketClient::reconnect()` on write failure (retry once, GTK3/Qt6 parity); pending loop lazily reconnects when socket is None; next `Activate` resyncs Config

**Medium:**
- [x] **B7**: **Removed the `ToggleKey::Alt` option** (YAGNI). Alt was never wired in any adapter (all forward `alt` to the app), so the daemon branch was dead code and setting `toggle_key="alt"` was a silent no-op. Wiring it would mean editing 3 languages (Wayland/C/Qt6) and risks swallowing app `Alt+key` shortcuts + Hyprland window ops. Removed the enum variant (`sidecar`) and the `switching.rs` arm; supported toggles are now `shift` / `ctrl+space` only
- [x] **B8**: engine no longer lets `'\x00'` (solo-modifier sentinel) leak into the buffer — `TableEngine::process_key()` absorbs it in every state before dispatch (was NUL garbage in Framework style)
- [x] **B9**: English-mode `KeyEvent` catch-all now returns `None` for `is_ascii_control()` keys (e.g. vertical tab `\x0b`) instead of committing them as literal text
- [x] **B10**: `SetChineseMode` with the same value is now a no-op (returns `Passthrough`) — no buffer clear, no `ModeChanged`
- [x] **B11**: selkey index formula `space_is_index0 ? idx+1 : idx` duplicated in 4 places — extracted to `sidecar::abs_index()` + `SelectionConfig::abs_index()`; Kotlin side has mirror note
- [x] **B12**: `hukiime-socket` Cargo.toml: `cin-parser` dep moved to `[dev-dependencies]` (only tests use it); `libc` moved to `[target.'cfg(unix)'.dependencies]` (getuid path only)
- [x] **B13**: `load_slots` silently swallows engines.toml parse errors — now a hard error (file is authoritative); empty engines.toml / all-entries-failed also bail instead of silently falling back to CLI args
- [x] **B14**: `hukiime-ctl`: duplicate `add` overwrites table files + appends duplicate entries — now bails with `already registered as engine [i]; use hukiime-ctl remove {i} first`; `remove` deletes the table files but only inside the tables dir and only when no other registered engine references them (user's original .cin is never touched)
- [x] **B15**: `eprintln!` candidate logging in production path (server.rs) — removed (both ShowCandidates sites); connection/parse operational logs kept
- [x] **B16**: Dead config: `CinTable.maxkey`, `CommitConfig.auto_full_up`, `SelectionConfig.endkeys` — removed (all parsed but never used by engine; `%maxkey`/`%endkey` directives now ignored, existing keys in toml still parse and are dropped)
- [x] **B17**: Android JNI double-free fixed — see 2026-08-30 (afternoon) session below
- [x] **B18**: Android: `/sdcard/input.cin` auto-import broken on API 33+ (permission dead); fixed — read from `getExternalFilesDir(null)` instead (per-app external dir, no permission needed, still `adb push`-able on Android TV); dropped now-unused `READ_EXTERNAL_STORAGE`

**Low / robustness:**
- [x] **B19**: CinParser `%selkey` parsing filters whitespace (`%endkey` was removed in B16); a stray space/tab in the value no longer becomes a selkey
- [x] **B20**: Multi-client: two apps (e.g. two GTK/QT windows) both connect and end up sharing ONE global `ServerState` (buffer + candidates + page + mode) — any app's `Activate`/reset wipes the other app's in-progress composition. Fixed 2026-08-31: **full per-client (per-connection) state** — `ServerState` is now a read-only shared engine template (`Arc<ServerState>` with `slots: Vec<EngineSlot>`); each socket connection gets its own `ClientState` (own `TableEngine` cloned via `ImeEngine::clone_box()`, own `SwitchingManager`/`all_candidates`/`candidate_page`/`current`). `NextEngine`/`GetStatus`/`GetEngines` are per-client. `ImeEngine` gained `Sync` (required for `Arc` across tasks) + `clone_box()`; `Clone` on `SidecarConfig`(+subconfigs)/`CinTable`/`TrieNode`. Server no longer needs `Mutex` (one task owns one client). 2 new server.rs tests (independent buffer across clients, per-client mode). Old investigation/refactor plan below is SUPERSEDED.
- [x] **B21**: `config_dir()` / `tables_dir()` now return `anyhow::Result<PathBuf>` and error when HOME is unset (was silently falling back to `/tmp`)
- [x] **B22** (partial): ime-core unit tests — 16 tests covering B4 (selkey/root conflict in Composing), enter/delete/backspace, trait object
- [x] **B23**: Android multi-ABI + `loadLibrary` guard — see 2026-08-30 (afternoon) session

### B20 Investigation (2026-08-31) — SUPERSEDED by the implementation in B20

**Goal:** stop two apps sharing one global composition. Each connection gets its own state.

**Adapter/connection model (verified):**
- **GTK3** (`im-hukiime.c`): one socket per app process (`sockfd` per `HukiimeIMContext`); opens on `focus_in`, closes on `focus_out`+80ms debounce or finalize. Multiple GTK apps → **multiple concurrent daemon connections**.
- **Qt6** (`hukiime_input_context.cpp`): one socket per app process (`m_sockfd` per `HukiimeInputContext`); opens on first message, closes only on destructor. Multiple Qt apps → **multiple concurrent connections**.
- **Wayland** (`hukiime-wayland/src/lib.rs`): **one** persistent socket + **one** `zwp_input_method_v2` instance serves ALL apps sequentially (compositor routes focus to that single `im`); `state.active: bool` is a single global flag. To the daemon, Wayland is **always one client** — per-client = per-connection degenerates to one.

**Conclusion:** the natural unit of per-client state = **one daemon socket connection**. This is true for all three adapters (Wayland just always has exactly one).

**Refactor plan (server.rs):**
- `ServerState` keeps **read-only engine definitions** (table/config/selkeys) as a shared template `slots: Vec<EngineDef>` + no global `current`/`all_candidates`/`candidate_page`.
- New `ClientState` (per connection): its own `TableEngine` + `SwitchingManager` + `all_candidates` + `candidate_page` + `current` (engine index) + (optional) `chinese_mode`. Constructed by cloning the shared definition for the chosen engine.
- `handle_client` gets a `ClientState` (not shared `Arc`) created at connect time; `process_message(msg, client: &mut ClientState)`.
- `ClientMessage::NextEngine`/`GetStatus`/`GetEngines` become per-client (each app can be on a different engine).
- `Clone` needed on: `SidecarConfig` (+`ModeConfig`/`SelectionConfig`/`CommitConfig`), `CinTable`, `TrieNode` — all recursive clone, no trait bound (`Send` still holds).

**Out of scope for now:** per-client `chinese_mode` global sync (two apps can independently be zh/en — desirable, not a bug).

### Architecture Quick-Reference

```
cin-parser (zero-dep) ─┐
sidecar (TOML schema) ──┼→ ime-core (ImeEngine trait + TableEngine state machine)
                        │         ↓
                  hukiime-socket (protocol + tokio server + multi-engine + SwitchingManager)
                        ↓
        ┌──────────────┼──────────────┬──────────────┐
  hukiimed/ctl   hukiime-wayland    GTK3 (.c)       Qt6 (.cpp)
                   (zwp_ime +         (GtkIMContext)  (QPlatformInput)
                    virtual_kbd)
  hukiime-tray (SNI, polls GetStatus 250ms)
  hukiime-test (socket integration test)

  Bypass: hukiime-android (JNI cdylib, engine runs inside IME process, no daemon)
```

Key code locations:
| Topic | Location |
|---|---|
| State machine enum + evaluate() quad-split | `crates/ime-core/src/lib.rs:40,205` |
| Ambiguous selection (selkey/root conflict) | `crates/ime-core/src/lib.rs:116-190` |
| `CommitAndCompose` (implicit select) | `crates/ime-core/src/lib.rs:14` (def), evaluate (trigger) |
| Per-client state (B20) | `crates/hukiime-socket/src/server.rs:57` (ClientState), `:45` (clone_slot) |
| process_message main state machine (per-client) | `crates/hukiime-socket/src/server.rs:160` |
| Pagination interception (page>0 selkey) | `crates/hukiime-socket/src/server.rs:316` |
| NextEngine cycle (per-client) | `crates/hukiime-socket/src/server.rs:184` |
| Shift-tap NUL sentinel | `crates/hukiime-socket/src/switching.rs:78` |
| Wayland key routing (14 branches) | `crates/hukiime-wayland/src/lib.rs:630-805` |
| Sticky routing (forwarded_keys) | `crates/hukiime-wayland/src/lib.rs:556,692-702` |
| Candidate popup (double-buffer, hide=attach null) | `crates/hukiime-wayland/src/lib.rs:124-317` |
| Android JNI bridge | `crates/hukiime-android/src/lib.rs` (9 static natives) |
| IME service + key handling | `android/app/src/main/java/com/hukiime/ime/HukiimeIME.kt` |
| Touch keyboard (canvas) | `android/app/.../DayiKeyboardView.kt` |
| Candidate bar (swipe paging) | `android/app/.../CandidateBarView.kt` |

### Medium Term
- [ ] xkbcommon integration (currently hardcoded US keyboard layout)
- [x] GTK3 candidate window: vertical list matching Qt6 (B33) / Wayland (B34, 2026-09-02)
- [~] XIM server support (for Wine/XWayland apps) — `crates/xim-immodule/` adapter **M1 E2E 實測通過**（test_xim_client 5 scenario 全綠：zh preedit / en commit 兩路都通）；**CJK 亂碼已修**（encoding 協商 CT/UTF8，`wire_encode()`）+ xterm 實測中文正常；**編輯鍵 idle forward 已驗證**（2026-09-13）：commit 後 BS/Space/Del/Tab forward 回 app 為正確行為（見 XIM-specific notes #10/#11），使用者確認「app 正常編輯即可」，`editing_key_scenarios()` E2E 4 鍵全 2 forwards 通過；候選視窗待補（技術計畫見 `docs/xim-impl-plan.md`）；Wine 端待實測
- [x] Android: handle .cin/.toml reload without restarting IME (2026-08-31)
- [x] hukiimed: hot reload on .cin/.toml/engines.toml change without restarting daemon (B28, 2026-09-01)
- [ ] 繁轉簡輸出模式 (Traditional→Simplified conversion on commit; char lookup table from OpenCC dict; toggle in UI; shared in ime-core)

### Long Term
- [ ] Chewing (注音) integration (`ChewingEngine: ImeEngine`)
- [ ] Windows TSF adapter (skeleton done in `windows-dev`; need preedit + candidate window + testing on VM)
- [ ] macOS IMKit adapter
- [ ] iOS keyboard extension

---

## Known Issues

1. **Keyboard layout**: hardcoded US keyboard evdev mapping
2. **Restart key flood**: restarting `hukiime-wayland` while keys are physically held
   causes Wayland compositor to replay buffered key events to the terminal.
   Workaround: ensure no keys are held before restarting, or use
   `stop && sleep 2 && start` instead of `restart`.
   `ExecStopPost=/bin/sleep 0.5` in service file helps but doesn't fully prevent it.
3. ~~**Multi-engine reload**: adding/removing engines via `hukiime-ctl` requires restarting hukiimed.~~ — **RESOLVED (B28, 2026-09-01)**: `hukiimed` polls the config files and calls `ServerState::install()` on change, so `.cin`/`.toml`/`engines.toml` edits now hot-reload live (see Completed 2026-09-01).
4. **Wine/XWayland**: XIM adapter `im-hukiime-xim` 已編譯完成（`crates/xim-immodule/`），E2E 實測通過——`test_xim_client` 5 scenario 全綠（zh preedit / en commit 兩路都通）；候選視窗尚未實現；Wine 端待實測
5. ~~**Qt6 first Shift**: first Shift after focusing may not trigger mode switch.~~ — **RESOLVED (B32, 2026-09-01)**: Qt6 module now uses a 350 ms `QTimer` tap-detection fallback so a lone Shift toggles mode even if the *release* event is dropped by Qt after focus; a Shift+letter combo (letter pressed before release) correctly does **not** toggle (see Completed 2026-09-01, 3).

---

## Environment

- OS: Debian GNU/Linux forky/sid
- WM: Hyprland 0.54.3
- Rust: 1.93.1 / GTK3: 3.24.52 / Qt6: 6.10.2
- Terminals: terminator, foot
- Browser: firefox

---

## Notes for AI assistants

1. After changing C (`im-hukiime.c`): `make && sudo install` + update immodules cache
2. After changing Rust: `cargo build` to verify before continuing
3. After changing Qt (`qt-immodule`): `cmake --build build && sudo install`
4. Testing: start `hukiimed` first, then `hukiime-wayland` (separate terminals)
5. Socket path: `/run/user/1000/hukiime.sock`
6. Use `hukiime-test` for socket-layer integration tests (no GUI needed)
7. Wayland keycode = evdev code (**do NOT subtract 8**)
8. Hyprland `done` event has no serial parameter
9. Before Python replace: `print('found:', old in content)` to verify
10. Qt6 plugin path: `QT_PLUGIN_PATH` must point to the **parent** of `platforminputcontexts/` (a flat dir silently falls back to the system-installed plugin)
11. Qt6 candidate window is a vertical list anchored near the focused widget (`cursorAnchorGlobal()`), not screen bottom-center (B33)
10. Avoid `sed -i 'Na\...'` inside macros — use Python replace instead
11. `delete_surrounding_text` doesn't work for terminals — use virtual keyboard keycodes
12. Key routing decision happens in Wayland adapter BEFORE sending to daemon
13. `forwarded_keys` must NOT be cleared on Activate/Deactivate (sticky routing across focus switches)
14. selkeys come from .cin file first, toml is fallback
15. PgUp=evdev 104, PgDn=evdev 109; routed as ClientMessage::PageUp/PageDown (not KeyEvent)
16. mods_locked must be included in cur_mods for Caps Lock to work correctly
17. Qt6 module: `setFocusObject` must call `QPlatformInputContext::setFocusObject` for proper IM init
18. Temp files should go to `/tmp/ramdisk/` not `/tmp/`
19. Multi-engine config: `~/.config/hukiime/engines.toml` takes priority over CLI args
20. `EngineSlot` is the per-engine unit in `ServerState.slots`; `ServerState.current` = active index
21. `SetChineseMode` uses struct variant `{ chinese: bool }` — serde internally-tagged enum cannot serialize newtype variants containing primitives (bool, int, etc.)
22. Ctrl+Shift detection: in `ctrl_held && is_shift_key` branch, before `ctrl_held || alt_held` forward
23. Tray SNI: left-click = toggle zh/en (SetChineseMode), right-click = NextEngine; icon from PNG or text fallback
24. Icon search order: `~/.config/hukiime/icons/{stem}.png` → `~/Projects/hukiime/icons/{stem}.png`
25. `hukiime-ctl add --portal` uses zenity (which wraps XDG portal on modern desktops)
26. After release rebuild: `cargo build --release -p hukiime-cli -p hukiime-tray`; install hukiimed, hukiime-wayland, hukiime-ctl, hukiime-tray
27. Mode popup (`pending_popup`) is deferred until Ctrl released — zwp_input_popup_surface_v2 needs valid cursor rect

### Windows-specific notes
19. Windows TSF development is on branch `windows-dev`
20. TCP socket port: `51423` (defined as `PORT` in `hukiime-socket/src/lib.rs`)
21. Build on Windows VM: `cargo build -p win-tsf` (requires MSVC toolchain)
22. Register DLL: `regsvr32 win_tsf.dll` / unregister: `regsvr32 /u win_tsf.dll`
23. `win-tsf` crate has `#![cfg(windows)]` — compiles as empty lib on Linux
24. TSF TODO: preedit via `ITfComposition`, candidate window (Win32 popup), `delete_surrounding` via `SendInput`

### Android-specific notes
25. Build: `cd android && export JAVA_HOME="/usr/lib/jvm/java-21-openjdk-amd64" && ./gradlew assembleDebug`
26. Requires `openjdk-21-jdk-headless` (JRE alone lacks `javac`)
27. Rust .so is built **automatically**: `./gradlew buildRustLibs` runs `cargo ndk` for all ABIs (arm64-v8a, armeabi-v7a, x86_64) and copies into `android/app/src/main/jniLibs/`; `assembleDebug` depends on it. It skips a rebuild when no `crates/**` source file is newer than the installed `.so` (cargo stays the source of truth). The `cargo-ndk` binary runs as a `cargo` subcommand (`cargo ndk …`), not a standalone `ndk`
28. `.cin` and `.toml` are NOT bundled — user imports via SetupActivity into `filesDir`
29. `KEY_MODE_TOGGLE = '\x00' (nul), not space — avoids conflict with space bar
30. Candidate selkey in Android is page-aware: page * 10 + relIdx, direct commit (bypasses engine)
31. Engine `candidates()` returns empty in Ambiguous state; press space after key to get candidates
32. Android SDK: `~/android-sdk/`, NDK: `28.0.13004108`, API: 34
33. Samsung One UI 7 suppresses `onCreateCandidatesView` / `setCandidatesViewShown` — do NOT use the system candidates view; always embed candidates in the input view instead
34. `onEvaluateInputViewShown()` overridden to return `true` — input view always shown (compact 1-row when physical keyboard connected)
35. Physical keyboard mode: CandidateBarView shows [中/EN] + IME name (chinese only) + candidates all in one row; [中/EN] tap toggles mode via `onModeToggle` callback

### XIM-specific notes

1. Build: `cd crates/xim-immodule && make`（`-l xcb-imdkit -l xcb-util -l xcb`）；`make all` 一次出 server + test client
2. X keycode = evdev + 8（US: h=43, a=38, ==21, Space=65, Shift_L=50, Ctrl_L=37, C=46）
3. Modifier masks: `XCB_MOD_MASK_SHIFT=1`、`XCB_MOD_MASK_CONTROL=4`、`XCB_MOD_MASK_1=8`
4. Imdkit sync 協議：client 端對每一則 `SYNCHRONOUS` 訊息自動回 `sync_reply`（`clientprotocolhandler.c` 三處 auto-ack）——IM 端 `use_sync_mode=true` / `use_sync_event=false`、無死鎖、pump X 事件即過
5. `client->sync` 只在 IM→client passthrough forward 時被設（`imdkit.c:846`），`_xcb_im_handle_sync_reply` 解鎖
6. XIM 端**放棄** solo-shift（push 模型物理收不到 release 事件）、只支援 Ctrl+Space 切模式
7. `show_candidates` 目前只 log 不彈窗（候選視窗待補；盲打階段）
8. 啟動：先起 daemon、再 `DISPLAY=:1 ./im-hukiime-xim &`、最後 `XMODIFIERS=@im=hukiime-xim <x11-app>`
9. `test_xim_client` 是程式化 E2E 測試（合成 `xcb_key_press_event_t` 經 `xcb_xim_forward_event` 送入 server；不需 xdotool/GUI）
10. **XIM encoding 協商**（CJK 必備）：commit/preedit 前必經 `wire_encode()` 依 `g_chosen_im_enc` 轉碼（UTF8 直送、CT 用 `xcb_utf8_to_compound_text`）。不可傳 NULL 給 `xcb_utf8_to_compound_text` 的 locale 參數；XLC 失敗回退裸 UTF-8 保底 ASCII。`main()` 先 `xcb_compound_text_init()`
11. **本機 X server 即時 keymap 已用 `xmodmap -pke` 實測**（US，2026-09-12）：q=24…p=33、a=38…l=46、`'`=48、z=52…m=58、`=21`、space=65、BS=22、Tab=23、Return=36、Del=119、←=113。routing gate `im-hukiime-xim.c:438` 對 BS/Space/Del/Return/ESC：`!(chinese_mode && composing)` 即 forward 回 app——**commit 之後（composing=false）這些鍵本就該歸 app 編輯**，非 bug

---

## Coding Guidelines

**Think Before Coding** — state assumptions explicitly, ask when uncertain, present options before choosing

**Simplicity First** — only implement what was asked, no speculative abstractions

**Surgical Changes** — touch only what's needed, preserve existing style

**Goal-Driven** — verify with `cargo build`/`make` after each change, outline plan for multi-step tasks
