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
4. **selkey/root conflict**: `'` is both a selkey (index 1) and a root key (Hao radical); a selkey that can form a valid longer entry **extends the buffer first** (extension wins, B4/B25 — gcin/xcin/PIME convention), it only selects a candidate when no extension exists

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
make                                    # build im-hukiime-xim + test_xim_client
sudo install -m 755 im-hukiime-xim /usr/local/bin/
DISPLAY=:1 im-hukiime-xim &             # start the XIM server (requires the daemon running)
XMODIFIERS=@im=hukiime-xim <x11-app>    # run an X11 app
DISPLAY=:1 ./test_xim_client            # automated E2E test (no xdotool needed)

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
# hukiime-wayland shuts down gracefully on SIGTERM (holds the grab until all
# held keys are released, ≤3 s), so `systemctl --user restart` is safe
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
- [x] XIM server adapter (X11/XWayland/Wine) — brand-new parallel C + libxcb-imdkit adapter in `crates/xim-immodule/`, zero changes to daemon/ime-core/existing adapters
  - [x] M1 PoC: XIM registration, IC lifecycle, event dispatch, commit "hi", passthrough — E2E verified
  - [x] `im-hukiime-xim.c` v2: routing aligned with GTK3 `filter_keypress`, B36 socket protocol (reply-marker + push/None-sentinel batch boundaries), Shift-tap NUL sentinel, Ctrl+Space toggle, Ctrl/Alt combo passthrough; candidate window + PgUp/PgDn paging added 2026-09-16 (see the items below)
  - [x] Imdkit sync protocol fully confirmed: the client side auto-acks every `SYNCHRONOUS` message with `sync_reply` (three auto-ack sites in `clientprotocolhandler.c`), `use_sync_mode=true`/`use_sync_event=false`, `client->sync` is only set during IM→client passthrough forward — no deadlock risk, pumping X events is enough
  - [x] `test_xim_client.c` (programmatic E2E test client, no xdotool/GUI needed): 5 scenarios (S1 Ctrl+C→forward, S2 Shift tap→press forward+release NUL, S3 h→commit/preedit, S4 Ctrl+Space→consumed, S5 h→complementary path); uses the `imdkit` client library (`-lxcb-imdkit`) + `xcb_create_nested_list` to build the IC + set_ic_focus; pumps `xcb_poll_for_event`+`xcb_xim_filter_event` so the auto-ack flows back
  - [x] Makefile gains a `test_xim_client` target + `all` (`make` builds both binaries at once)
  - [x] **E2E passed in practice** (2026-09-12): S1 forward, S2 press forward+release consumed, S3 preedit, S4 consumed (daemon flushed the composing buffer as a Commit), S5 commit h — both paths (ZH preedit / EN commit) work
    - **Three client-side gotchas**: (1) `xcb_xim_open` is async; the three reply steps of the open protocol (OPEN → ENCODING → EXTENSION) must be advanced via the local pump `xcb_poll_for_event` + `xcb_xim_filter_event` to push imdkit's `open_state` to `XIM_OPEN_DONE`; the create_ic retry loop pumps one round and retries, `sent==false` does NOT break. (2) The reply callback of `xcb_xim_create_ic` must NOT be NULL (when imdkit receives CREATE_IC_REPLY with `callback.create_ic==NULL` it does not notify the client, `g_ic` is never set). (3) The daemon flushes the composing buffer into a `Commit` on `SetChineseMode` (server.rs:461-463) — before S4's Ctrl+Space, S3 leaves a preedit residual, so the client receives `R_COMMIT` instead of `R_NONE`; the S4 assertion now accepts `R_COMMIT` as valid.
  - [x] **CJK mojibake fix** (2026-09-12): XIM commit is a byte-level protocol; `xcb_im_commit_string` (imdkit) does not transcode. X11 clients (xterm/Wine) default to COMPOUND_TEXT, so raw UTF-8 is decoded as single-byte chars → all CJK garbled. Fix: the adapter advertises `{UTF8_STRING, COMPOUND_TEXT}`, records the client's chosen encoding from `XCB_XIM_ENCODING_NEGOTIATION` (`g_chosen_im_enc`), and `wire_encode()` converts before sending commit/preedit per the negotiated result (UTF8 sent as-is / CT via `xcb_utf8_to_compound_text` / XLC failure falls back to raw UTF-8); `main()` calls `xcb_compound_text_init()`. GTK3/Qt6/Wayland use straight UTF-8 throughout and have no such bug (XIM path only). Verified with xterm: CJK OK.
  - [x] **Editing keys (BS/Space/Del/Tab) routing investigation** (2026-09-12): report "typing Chinese, then BS/Space/Del/Tab deletes randomly" → server log confirms all these keys are `forward()`ed back to the app (`composing=false`, the char is already committed), not sent to the daemon. This is correct behavior: after commit, editing is the app's job (BS backspace / Space insert space / Del delete char / Tab insert tab), hukiime does not intervene. **Next-day conclusion**: the user confirmed "the app editing normally is enough" (= forwarding to the app is correct), see the E2E verification below.
  - [x] **Editing-key idle-forward E2E verification** (2026-09-13): user's conclusion "app editing normally is enough" (forward to the app is correct, no whole-char backspace needed). `test_xim_client.c` gains `editing_key_scenarios()`: press ESC first (daemon `key=='\x1b'` → `engine.reset()` → `Reset`, clears composing), then verify BS(22)/Space(65)/Del(119)/Tab(23), asserting press+release = 1 forward each (2 total) per key; all 4 keys pass with 2 forwards. Key gotcha: BS press once measured "only 1" when tested right after S5 (which leaves composing='h') — this is a **test-ordering** issue, not an adapter bug: with composing=true, BS by design goes to the daemon to clear composing; adding the ESC reset to idle makes all 4 keys normal. Also added `setvbuf(stdout,_IOLBF)` to fix fully-buffered stdout causing stderr (the forward count) to appear before stdout (scenario titles), garbling the output order.
  - [x] **Candidate window** (2026-09-16): `show_candidates` is no longer log-only — it now self-draws an `override_redirect` popup (cairo over a separate `g_xdisp` Xlib connection) anchored at the X pointer (`XQueryPointer`). The IM renders the list from the daemon's page slice; the client (imdkit) never receives a candidates callback, so selection stays on the physical selkeys. E2E: `=`→preedit, `a`→`[ａ Ａ]` window `60x56` at pointer, **Space slot 0 → daemon commits `utf8[efbc81]` = `ａ` U+FF41**; `xwininfo` confirms the 60x56 window. Screenshots blocked by `X_GetImage` `BadMatch` on the `:1` server (`import`/`xwd`), so the committed char is verified on the server log's pre-CT UTF-8 hexdump
  - [x] **CT-through commit note**: imdkit's `_xcb_xim_handle_commit` passes the wire bytes to the callback un-transcoded, so against COMPOUND_TEXT the client's `committed_string` is CT-escaped (not raw UTF-8); tests assert routing (R_COMMIT) on the client and the exact char on the server log's hexdump
  - [x] **PgUp/PgDn paging** (2026-09-16): `route_press` sends `page_up`/`page_down` for XK 112/117 (im-hukiime-xim.c:597). E2E `paging_scenario()`: `x` (11 cands) page 0 `n=10 '水'` → PgDn page 1 `n=1 '㐅'` → PgUp page 0 `n=10` (server log); paging keys consumed by the adapter (client `R_NONE`)
  - [x] **im-config + systemd install** (2026-09-20): `im-hukiime-xim` → `/usr/local/bin/`; `25_hukiime-xim.{conf,x11_env,x11_launch}` → `/usr/share/im-config/data/`; `hukiime-xim.service` → `~/.config/systemd/user/` + enabled (auto-start at boot). `im-config -l/-n` does not run inside a Wayland session (by design) — XIM routing on this host comes from Hyprland `env.lua`; fixed its `XMODIFIERS` name mismatch: was `@im=hukiime`, the server registers as `hukiime-xim` (im-hukiime-xim.c:795), corrected to `@im=hukiime-xim`
  - [x] **Wine live test** (2026-09-20): `wine notepad.exe` under XWayland `:1` with `XMODIFIERS=@im=hukiime-xim` types Chinese via the XIM server; keys injected with `xdotool key` — full Wine end-to-end path confirmed
  - Technical plan: `docs/xim-impl-plan.md` (M1 function mapping + risks R1–R10); decisions: follow the fcitx5 5.1.21 `src/frontend/xim/` blueprint, **do not use** gcin's private wire, XIM side drops solo-shift (the push model physically cannot receive the release), only support Ctrl+Space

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
- [x] **B31**: Android touch keyboard "1/2 symbol page" previously auto-switched `chinese_mode` to English (`symAutoSwitchedToEn`), so the `=` on the symbol page (Dayi extend key) got treated as English and committed directly, never entering the engine's extend logic
  - Fix (Kotlin): `DayiKeyboardView.kt` removed the `symAutoSwitchedToEn` field + the mode-toggle logic on KEY_SYM; changed to a pure `symPage = !symPage` toggle
  - Effect: in Chinese mode, pressing 1/2 → enters the symbol page with `chinese_mode` unchanged; on the symbol page pressing `=` → enters engine extend (candidates 區 ′ "…); pressed `!` `@` etc. shifted symbols on the symbol page → commit directly (`shiftedSymbols` path unchanged)
  - Physical keyboard unaffected (was already correct)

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

### Completed ✓ (2026-10-04)
- [x] **B38**: GTK3 adapter — `composing` stuck TRUE after the first commit, so Enter/Del/BackSpace/ESC were swallowed from the app. `ctx->composing` was only updated in the `preedit` branch of `handle_response`; the `commit` and `reset` branches cleared `preedit` but never the flag, so the idle-forward gate `!(chinese_mode && composing)` (im-hukiime.c:699) never re-opened after the first commit in Chinese mode. Fix: set `ctx->composing = FALSE` in both the `commit` and `reset` branches (Qt6/XIM already mirrored the flag correctly). `gcc -Wall -Wextra` clean.
- [x] **B39**: Qt6 adapter — dead duplicate `else if` branches in `handleResponse`: `config` appeared twice (first an **empty** body shadowing the real parser → daemon `Config` with selkeys/space_is_index0 was silently ignored after engine switch/hot reload) and `reset`/`commit` twice (the `hideCandidates()` copies unreachable → Reset left a stale candidate window). Fix: removed the empty `config` branch so the real parser is reachable, added `hideCandidates()` to the live `reset` branch, deleted the dead duplicates. `cmake --build` clean.
- [x] **B40**: GTK3 + XIM adapters — raw `write()` on a dead daemon socket raises SIGPIPE and **kills the host application** (the IM module lives inside the app process) or the XIM server the first time it writes after a daemon restart; the existing reconnect/retry paths never run. Fix: `write()` → `send(..., MSG_NOSIGNAL)` at all 3 sites (GTK3 `send_message` ×2, XIM `ctx_send` ×1) — EPIPE is returned and reconnect works. Chose per-send `MSG_NOSIGNAL` over process-wide `signal(SIGPIPE, SIG_IGN)`: an IM module must not change the host app's global signal disposition. gcc/cmake clean.
- [x] **B41**: Qt6 adapter — `sendMessage` still used raw `::write()` on the daemon socket: the same SIGPIPE kill as B40, missed in the B40 sweep. Fix: `::send(..., MSG_NOSIGNAL)` (`readOneBatch` uses `::read`, unaffected). `cmake --build` clean.
- [x] **B42**: daemon — `ClientState::reload()` panicked on `self.slots[self.current]` when the client had connected during the B37 bind-then-load window (live slots empty because the bank was empty at connect time) and `install()` later landed the bank: the first reload panicked, the connection was dropped, defeating B37's "queue on the listener, get a benign reply". Fix: build `commit_text` via `self.slots.get(self.current)` — empty slots simply have no buffer to carry over, then the normal rebuild proceeds. New regression test `reload_from_empty_client_slots_does_not_panic`; hukiime-socket 11/11 green, clippy only pre-existing warnings.
- **Files**: `crates/gtk-immodule/im-hukiime.c` (B38 composing flag ×2, B40 send ×2); `crates/qt-immodule/hukiime_input_context.cpp` (B39 branch chain, B41 send ×1); `crates/xim-immodule/im-hukiime-xim.c` (B40 send ×1); `crates/hukiime-socket/src/server.rs` (B42 reload guard + test); docs: this entry + `docs/STATUS.md` B38–B42 rows.
- **Deploy**: `hukiime_lib_deploy` (build + install + immodules cache) + `hukiime_deploy` (daemon release + restart) + `systemctl --user restart hukiime-xim`; GTK/Qt apps must be restarted to load the new .so.

### Completed ✓ (2026-09-16)
- [x] **B37**: Tray flashes the red "?" disconnected icon at boot — the system-tray host (waybar) fetches `icon_pixmap` the instant the SNI item registers, and at that moment `hukiime-tray`'s shared state was still the initial `connected:false`, so the **first visible frame was always** the red "?" (the only place that glyph is drawn, `render_text_icon(false,false)`); it only flipped to 中/EN after the poll loop's first 250 ms tick. Compounded by the daemon socket not existing until `load_slots()` finished parsing the `.cin`/`.toml` tables (`Type=simple` only guarantees the process started, not that the socket was bound).
  - **Fix 1 (tray, `crates/hukiime-tray/src/main.rs`)**: `main()` now runs a **bounded pre-registration** `query_status()` retry loop (8 × 250 ms) *before* registering with the SNI watcher — reads the daemon's real state into `state` first, so the first icon waybar fetches already reflects the daemon (中/EN). A genuine daemon-down keeps the "?" (the intended "not connected" warning) and the poll loop below still recovers it later. Extracted a `disconnected_state()` helper shared by the initial value and the poll-failure path (no more duplicated struct literal).
  - **Fix 3 (daemon, `hukiime-socket/src/server.rs` + `hukiime-cli/src/bin/hukiimed.rs`)**: `ServerState::new_empty()` starts with **no engine bank** but a live socket. `hukiimed` `main()` now: `new_empty()` → `early_bind()` (unix `UnixListener` / windows `TcpListener`) binds the socket **the instant the daemon starts** → `tokio::task::spawn_blocking(load_slots)` → `install()`. Clients that connect during the brief parse now queue on the listener and get a benign reply instead of `ECONNREFUSED`; the wayland adapter re-sends on the next focus / the tray re-polls, so it self-heals the moment `install()` lands the bank (< 1 s). `spawn_blocking` is **required**: `#[tokio::main]` is current-thread, so a blocking parse run directly on the async task would stall the runtime and the socket would never come up first.
  - **Safety for the bind-then-load window**: `run_server()` (both `cfg` variants) now receives the **pre-bound listener** instead of binding itself. `process_message()` gained an **empty-bank guard** at the top: `if state.slots.is_empty() { return vec![ServerMessage::None]; }` — covers *any* message (incl. `GetStatus`, which would otherwise index `slots[cur]` and panic) with no desync; the normal reply path (`send_batch(…, is_reply=true)`) still wraps it as `{"type":"reply"}` + `{"type":"none"}`, so the B36 batch invariant holds.
  - **Verified**: `cargo build --workspace` + `cargo test --workspace` green (ime-core 26, hukiime-socket 10, tray 1, sidecar 2, cli 9); release built, installed to `/usr/bin/`, `hukiimed`+`hukiime-tray` restarted — first boot frame is now the correct 中/EN, no "?" flash (full reboot re-check recommended to confirm the original open-boot race is gone).
  - **Files**: `crates/hukiime-socket/src/server.rs` (new_empty, run_server, process_message guard); `crates/hukiime-cli/src/bin/hukiimed.rs` (main + early_bind); `crates/hukiime-tray/src/main.rs` (pre-registration query + disconnected_state); docs: this entry + `docs/STATUS.md` B37 row.

### Completed ✓ (2026-09-02, 2)
- [x] **B35**: After the tray flipped the mode back to Chinese, input stopped working — three root causes stacked:
  - **(a) mode was per-client originally (B20's old design)**: the tray is an independent connection; its `SetChineseMode` only flips its own `ClientState.switching.chinese_mode`, **having no effect on the adapter connection that is actually typing**. "tray switches back to Chinese" was never cross-client to begin with.
  - **(b) double-send (daemon)**: after making mode shared, `set_chinese_mode()` publishes on the watch once, and `process_message`'s responses carry another `ModeChanged`, so the same flip is sent twice as `[ModeChanged, None]`. The client `send()` always "reads until the first None then breaks" → the first copy is treated as the reply, the second stays lingering in the socket buffer → the next `send()` reads the previous one's residue → **permanent off-by-one protocol desync** (every subsequent request is off by one slot).
  - **(c) cross-client pushes go unread (adapter)**: the daemon actively pushes `[ModeChanged, None]` onto the adapter's long-lived connection; but the main loop's `libc::poll` only watches the Wayland `connection_fd`, **not the daemon socket fd** → pushes pile up in the unread region → `state.chinese_mode` never updates, all keys go vk (English).
  - **Design change**: zh/en mode becomes **globally shared** (single IME state, fcitx/ibus convention; consistent with the tray's "one IME, one mode" semantics) — `ServerState.chinese_mode: AtomicBool` + `mode_tx: watch::Sender<bool>` (`set_chinese_mode()` publishes only on an actual flip, B10 no-op does not send) + `subscribe_mode()`. This **reverses** B20's per-client mode (B20's investigation section "out of scope: per-client chinese_mode global sync" is implemented here); buffer/candidates/pagination/engine index remain per-client.
  - Fix (daemon, `hukiime-socket/src/server.rs`): `SwitchingManager` struct removed → `switching.rs` changed to the pure function `detect_switch(msg, config, current) -> Option<bool>` (`ClientState` no longer holds a `switching` field); `handle_client` changed to `tokio::select! { biased; _ = mode_rx.changed() => push [ModeChanged]; line = timeout(RELOAD_POLL, next_line) => ... }` so "another client's flip" can be proactively pushed to this connection; the line-read branch records `prev_mode`/`carried_mode` before/after `process_message` (computed before `send_batch` shifts), and after `send_batch`, if "shared mode was flipped **and** this batch already carried a `ModeChanged`" → `mode_rx.borrow_and_update()` eats that trigger (**otherwise** the select! arm would send a second copy → root cause (b)). `Deactivate-FW` relies on exactly this push (its responses carry only `Reset`), so it **must not** blindly eat on every flip.
  - Fix (adapter, `hukiime-wayland/src/lib.rs`): `SocketClient::reader_fd()` (fd for poll) / `read_until_sentinel()` (reads exactly one `None`-terminated batch, extracted from `send`) / `drain_pushes()` (`poll(fd,0)` gate + reads a complete batch, empty batch → break to avoid POLLHUP spin); `ImeState::apply_response()` extracts the response match (`ModeChanged` dedup `chinese != self.chinese_mode`); the main loop now polls `[Wayland fd, daemon socket fd]` simultaneously (when there is no socket, fd=-1, POSIX poll ignores it), sock POLLIN → `drain_pushes` + `apply_response` (**before the second dispatch**, state updated before pending Wayland events are processed).
  - Protocol invariant: every batch ends with `{"type":"none"}\n`, `read_until_sentinel` reads exactly one batch → (b)(c) both uphold this same invariant.
  - Tests: `switching.rs`'s 4 tests rewritten as pure `detect_switch` functions; `b20_mode_is_per_client` **flipped** to `b20_mode_is_shared` (b switches to Chinese → a also changes, and vice versa — single IME semantics); `reload_preserves_mode_and_commits_leftover_buffer` re-uses shared. ime-core 26 / switching 4 / sidecar 2 / tray 1 / cli all green
  - Verified: workspace `cargo build` + `cargo test` all green; after release build + install + service restart, live testing OK (tray flips mode → the typing side switches instantly, no desync)
  - Side effect: the GTK3 / Qt6 adapters also use a `send()` that "reads until the first None to end the batch", so (b)'s double-send is **potentially** a risk for them too (same long-lived connection, same flip double-sending a batch → the first line the next `send()` reads is actually the previous push, not this reply); GTK3 closes the socket on focus_out (residual batch discarded), Qt6's long-lived connection in practice usually has the flip self-triggered, so the risk is lower but not immune. This fix repairs (b) on the daemon side, eliminating the latent issue in all three adapters at once; the (c) symptom "cross-client push goes unread" is only observable on the Wayland adapter (GTK3/Qt6 get ModeChanged via their own request-response)

### Completed ✓ (2026-09-02, 3)
- [x] **B36**: Every key press's reply was "one key late" (the push queue ahead of the reply was mistaken for the reply, causing a permanent off-by-one protocol shift) — this is the **formal solution** to root cause (b) mentioned in B35's side-effect section. B35 suppressed the double-send on the daemon side and mitigated the symptom, but the structural problem "push batch and reply batch look identical (both `[..., none]`)" remained — any active push (tray flipping shared mode, hot reload, Deactivate-FW) that happened to be read right before a client's reply would be taken as that client's response, and the real reply became the next request's residue → every request shifted by one slot.
  - **Design change**: the protocol layer introduces a **reply marker** (protocol-level, structured distinction of push / reply, replacing the fragile convention of "guessing from the first line's content") — `ServerMessage` gains a `Reply` unit variant (serialized as `{"type":"reply"}`). Every server→client transmission is a **batch** (ending in a `{"type":"none"}` sentinel):
    - **Reply batch** (response to a request): first line `{"type":"reply"}` → payload → `none`
    - **Push batch** (server-initiated): no `reply` first line, first line is payload → `none`
    - Clients always "read a whole batch"; on a push (no marker) they apply it and **keep waiting**, stopping only when a reply is read (first line has the marker). A push can never be mistaken as a reply.
  - Fix (daemon `hukiime-socket/src/server.rs`): `send_batch(writer, msgs, is_reply)` — when `is_reply=true` it writes `{"type":"reply"}` first, filters `None`/`Reply` out of the payload, and ends with `{"type":"none"}`. The 4 call sites are classified: reload push→`false`, mode push→`false`, parse-error→`true`, normal reply→`true`.
  - Fix (adapter Wayland `hukiime-wayland/src/lib.rs`): `read_line`/`read_first_line`/`read_body`/`read_batch`/`read_reply` (`send()` now calls `read_reply()`, looping until a `Reply`-led batch); `drain_pushes()` switches to `read_batch` (a push's first line is always payload); `apply_response` match gains a `Reply` arm.
  - Fix (GTK3 `gtk-immodule/im-hukiime.c`): new `read_and_apply_reply()` — batch-aware, checks the first line for `reply`, applies pushes and stops only on a reply; `send_message`'s read section now calls it.
  - Fix (Qt6 `qt-immodule/hukiime_input_context.cpp`): `readOneBatch(bool *is_reply)` — `is_reply` is classified from the **first complete line** (not the first recv chunk; avoids misclassification when the marker is split across two recvs); `sendMessage` loops `readOneBatch` until reply or EOF (guard 8); removed dead `socketHasData()` (the old drain-until-empty was insufficient: `socketHasData()` returns false when the reply has not yet entered the buffer → the next key reads the previous key's residue, still the same off-by-1; switching to a marker "blocking until reply" fixes it at the root).
  - `hukiime-tray` / `hukiime-test` verified compatible, no changes needed (`Reply` deserializes fine, doesn't trip the `None` break).
  - Tests: 2 wire-format tests in `hukiime-socket` (`reply_batch_wires_as_reply_marker_first` + `push_batch_wires_without_reply_marker`, using `tokio::io::duplex` socket pairs, byte-level assertions on marker/payload/sentinel order).
  - Verified: workspace `cargo build` + `cargo test` all green (hukiime-socket 10 tests); `gcc -Wall -Wextra` (GTK3) + `cmake --build` (Qt6) with no warnings; no new clippy warnings. Requires `make && sudo install` (GTK3) + Qt6 .so reinstall + service restart, then live testing.
  - Docs: AGENTS.md "Batch wire format" + `ServerMessage::Reply`; `docs/STATUS.md` B36 row.

### Completed ✓ (2026-09-02)
- [x] **B34**: GTK3 candidate window — single-row `GtkLabel` (10 candidates crammed into one line) → **vertical candidate list**, aligned with Qt6 (B33) / Wayland
  - `im-hukiime.c`: global changed to `g_candidate_list` (`GtkBox` vertical); `candidate_window_add_row()` gives each candidate a row of "selkey label + candidate text" (slot 0 = ␣ when `space_is_index0`); `candidate_window_show(cands[], n, selkeys, space_is_index0, cursor…)` clears and rebuilds on every call
  - `handle_response`'s `show_candidates` now collects raw candidates `gchar **[10]` (label logic moved to the view side) instead of concatenating a single-row string
  - `set_cursor_location` extracts a shared `candidate_window_position()` — the positioning math was previously duplicated in show + set_cursor_location (each with its own monitor_geo + clamp + move); now unified
  - Cursor tracking, monitor clamp, and flip-above-on-overflow unchanged (GTK3 already followed the cursor; only the layout changed to a vertical list this time)
  - Verified: `gcc -Wall -Wextra` compiles clean; `cargo build` + `cargo test` (9+1+2+7+26+2) all green; requires `make && sudo install` + immodules cache update before live testing

### Completed ✓ (2026-09-01, 5)
- [x] **B33**: Qt6 candidate window — single-row QLabel fixed at screen bottom-center → **vertical candidate list + cursor-following position**
  - `showCandidates(const QStringList &candidates)` — one `QFrame` row per candidate (selkey label + candidate text); slot display still obeys `space_is_index0` (slot 0 = ␣); dark background light text, rounded corners, `Qt::Popup`
  - Cursor-following: `cursorAnchorGlobal()` calls `QWidget::inputMethodQuery(Qt::ImCursorRectangle)` (public virtual; `QLineEdit`/`QTextEdit` etc. all override it to return the real cursor rect in widget coordinates) then `mapToGlobal`; with no widget, falls back to below the main screen center; the window prefers below the cursor, flips above on overflow, and clamps to `availableGeometry`
  - Gotcha: the first version anchored at the widget's bottom-left via `mapToGlobal(0, height)` → candidates always landed at the **line start** instead of following the cursor (the Wayland path was fine, because the compositor positions via `set_cursor_rectangle`); fixed after switching to `inputMethodQuery`
  - `handleResponse`'s show_candidates parsing now collects raw candidates `QStringList` (label logic moved to the view side); the window rebuilds its layout on every update
  - Verified: `cmake --build build` green; `QT_IM_MODULE=hukiime QT_PLUGIN_PATH=<dir>/platforminputcontexts` structure + a minimal Qt6 line-edit app shows the vertical list + cursor positioning correctly (qterminal on the same path)
  - Pitfall (hit in practice): `QT_PLUGIN_PATH` must point to the **parent** directory containing the `platforminputcontexts/` subdir (Qt's search path is `QT_PLUGIN_PATH + /platforminputcontexts/`); pointing directly at a flat dir **silently** falls back to the stale .so in the system directory

### Completed ✓ (2026-09-01, 3)
- [x] **B32**: Qt6 physical-keyboard Shift detection — fixed two things: (1) Known Issue #5 "first Shift after focus doesn't toggle mode"; (2) combo false-trigger (holding Shift, mashing letters, then releasing — the release was misjudged as a "lone Shift" and toggled mode once more)
  - Root cause (1): the old logic relied on the Shift **release** event arriving to send the NUL sentinel; in Qt the first Shift release after focus often never arrives (or `m_shift_pending` was not set correctly on press), so the toggle failed and any other key had to be pressed first to init the IM
  - Root cause (2): mid-combo (Shift+A×N) only `m_shift_armed` was cleared but `m_tap_pending` was not reset, so on Shift release the condition still held → a false sentinel was sent
  - Fix (crate `qt-immodule`, pure C++, no daemon/engine changes): `HukiimeInputContext` introduces a `QTimer *m_shift_timer` (350 ms single-shot) + two flags: `m_tap_pending` (Shift pressed, awaiting release) and `m_sent_after_arm` (any non-Shift key was pressed after arming)
    - **Press**: `m_tap_pending=true`, `m_sent_after_arm=false`, `timer.start(350)`
    - **Any non-Shift key press** (while `m_tap_pending`): `m_sent_after_arm=true`, `timer.stop()` → classified as a combo, no sentinel on the later release
    - **Release**: always clears `m_tap_pending`; sends `send_shift_sentinel()` only when `!m_sent_after_arm` (a genuine lone tap)
    - **Timer expiry** (release never arrived and no other key was ever pressed): fallback send — resolves Known Issue #5 (first Shift release dropped)
    - Idempotency: the release path and the timer path share the `m_tap_pending` gate, so no double-send
  - Behavior: lone Shift tap = toggle mode; Shift+A×N = types A×N and does **not** toggle; Ctrl/Alt+Shift = combo, no toggle
  - Verified: `cmake --build build` compiles green; `grep -c` confirms the new diagnostic strings are in the .so; live test (qterminal with `QT_PLUGIN_PATH` pointing at the self-built .so): `shift press (arm)` → `shift sentinel sent (mode toggle)` (lone tap toggles correctly), the combo path logs `shift combo detected, cancel sentinel` + `shift combo release, no toggle` (no false toggle anymore); Rust workspace build + `cargo test` 47 tests green
  - Note: the diagnostic `qDebug` (`[hukiime] shift …`) was removed from the production path on 2026-10-08

### Pending Fixes (B numbers consistent with docs/STATUS.md)

**High priority:**
- [x] **B1**: `server.rs` references `crate::PORT` but it was **not defined anywhere** — Windows build of `hukiime-socket` fails. Fixed: `pub const PORT: u16 = 51423;` in `hukiime-socket/src/lib.rs`
- [x] **B2**: `Deactivate`/`Activate`/mode-switch paths in `server.rs` never clear `all_candidates`/`candidate_page` (only `NextEngine` did) → paginating to page 2, losing + regaining focus, pressing selkey commits **stale candidates**. Fixed: `ServerState::reset_composition()` called on all three paths
- [x] **B3**: page>0 selkey out-of-range fell through to engine, whose `candidates` is the full list → commits wrong (page 0) candidate. Fixed: daemon returns `None` and swallows
- [x] **B4**: Composing state swallowed selkey unconditionally (`handle_composing`) — broke Dayi's `'` (selkey AND root, Hao radical) when prefix has no candidates yet but a longer prefix exists. Fixed: `is_valid_prefix` extension check before swallowing (reactivated `TrieNode::is_valid_prefix`); 16 ime-core tests pass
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
- [x] **B22**: ime-core unit tests — 47 tests: B4/B24/B25/B26/B29/B30 regressions + full state-machine coverage (Idle/Composing/Ambiguous/CandidateOpen control keys, space semantics with/without `space_is_index0`, implicit selection `CommitAndCompose`, NUL sentinel in all 4 states, `clone_box` independence, preedit keyname formatting) — completed 2026-10-08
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
- [x] XIM server support (for Wine/XWayland apps) — `crates/xim-immodule/` adapter **fully done** (test_xim_client scenarios all green: both zh preedit / en commit paths work); **CJK mojibake fixed** (encoding negotiation CT/UTF8, `wire_encode()`) + xterm CJK verified; **editing-key idle forward verified** (2026-09-13): after commit, forwarding BS/Space/Del/Tab back to the app is correct behavior (see XIM-specific notes #10/#11), user confirmed "the app editing normally is enough", `editing_key_scenarios()` E2E 4 keys all pass with 2 forwards; **candidate window E2E verified** (2026-09-16): self-drawn cairo popup at the pointer, Space slot 0 commits `ａ` U+FF41, `xwininfo` 60x56 override-redirect window; **PgUp/PgDn paging E2E verified** (2026-09-16): `x` (11 cands) page0 n=10 / page1 n=1 / page0, keys consumed; im-config + systemd installed (2026-09-20); **Wine live test passed** (2026-09-20, `wine notepad.exe` types Chinese via XWayland `:1`)
- [x] Android: handle .cin/.toml reload without restarting IME (2026-08-31)
- [x] hukiimed: hot reload on .cin/.toml/engines.toml change without restarting daemon (B28, 2026-09-01)
- [ ] Traditional→Simplified output mode (conversion on commit; char lookup table from OpenCC dict; toggle in UI; shared in ime-core)

### Long Term
- [ ] Chewing (Bopomofo) integration (`ChewingEngine: ImeEngine`)
- [ ] Windows TSF adapter (skeleton done in `windows-dev`; need preedit + candidate window + testing on VM)
- [ ] macOS IMKit adapter
- [ ] iOS keyboard extension

---

## Known Issues

1. **Keyboard layout**: hardcoded US keyboard evdev mapping
2. ~~**Restart key flood**: restarting `hukiime-wayland` while keys are physically held causes Wayland compositor to replay buffered key events to the terminal.~~ — **RESOLVED (2026-10-06)**: the adapter now handles SIGTERM/SIGINT gracefully — an async-signal-safe handler writes to a self-pipe that wakes the main loop, which keeps the keyboard grab active and waits (≤3 s) for every physically held key (`keys_down`) to be released before releasing the grab and exiting; with no keys held it exits immediately. `ExecStopPost=/bin/sleep 0.5` removed from the service file. SIGKILL/crash still replays (unavoidable). See docs/STATUS.md 2026-10-06.
3. ~~**Multi-engine reload**: adding/removing engines via `hukiime-ctl` requires restarting hukiimed.~~ — **RESOLVED (B28, 2026-09-01)**: `hukiimed` polls the config files and calls `ServerState::install()` on change, so `.cin`/`.toml`/`engines.toml` edits now hot-reload live (see Completed 2026-09-01).
 4. **Wine/XWayland**: XIM adapter `im-hukiime-xim` compiled and done (`crates/xim-immodule/`), E2E verified — `test_xim_client` scenarios all green (both zh preedit / en commit paths work); **candidate window + PgUp/PgDn paging implemented and E2E verified** (2026-09-16, see Completed 2026-09-12); im-config/systemd installed (2026-09-20); **Wine live test passed** (2026-09-20)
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

1. Build: `cd crates/xim-immodule && make` (`-l xcb-imdkit -l xcb-util -l xcb`); `make all` builds both the server + test client
2. X keycode = evdev + 8 (US: h=43, a=38, ==21, Space=65, Shift_L=50, Ctrl_L=37, C=46)
3. Modifier masks: `XCB_MOD_MASK_SHIFT=1`, `XCB_MOD_MASK_CONTROL=4`, `XCB_MOD_MASK_1=8`
4. Imdkit sync protocol: the client side auto-acks every `SYNCHRONOUS` message with `sync_reply` (three auto-ack sites in `clientprotocolhandler.c`) — IM side `use_sync_mode=true` / `use_sync_event=false`, no deadlock, pumping X events is enough
5. `client->sync` is only set during IM→client passthrough forward (`imdkit.c:846`); `_xcb_im_handle_sync_reply` unlocks it
6. XIM side **drops** solo-shift (the push model physically cannot receive the release event); only Ctrl+Space mode switching is supported
 7. **Candidate window** (2026-09-16): `show_candidates` self-draws an `override_redirect` cairo popup anchored at the X pointer (`XQueryPointer`); the IM renders the daemon's page slice, the client never receives a candidates callback, selection stays on the physical selkeys. Window geometry `60 x (n*28)`; E2E verified `=a`→`[ａ Ａ]` Space slot0 commits `ａ` U+FF41 (see the Completed 2026-09-12 section)
 7a. **CT-through commit** (2026-09-16): imdkit's `_xcb_xim_handle_commit` passes wire bytes to `commit_string` un-transcoded — against COMPOUND_TEXT the client callback sees CT-escaped bytes (e.g. `ａ` → `1b 25 47 ef bd 81 1b 25 40`), not raw UTF-8. Tests assert routing (R_COMMIT) on the client + the exact char on the server log's pre-CT UTF-8 hexdump
 7b. **PgUp/PgDn** (2026-09-16): `route_press` routes XK 112/117 to the daemon as `{"type":"page_up"}` / `{"type":"page_down"}` (im-hukiime-xim.c:597); daemon slices `all_candidates` at `PAGE_SIZE=10` (server.rs:380-384); paging keys are consumed by the adapter (client `R_NONE`)
8. Startup: start the daemon first, then `DISPLAY=:1 ./im-hukiime-xim &`, finally `XMODIFIERS=@im=hukiime-xim <x11-app>`
9. `test_xim_client` is a programmatic E2E test (synthesizes `xcb_key_press_event_t` and feeds it to the server via `xcb_xim_forward_event`; no xdotool/GUI needed)
10. **XIM encoding negotiation** (required for CJK): commit/preedit must go through `wire_encode()`, transcoding per `g_chosen_im_enc` (UTF8 sent as-is, CT via `xcb_utf8_to_compound_text`). Do NOT pass NULL for the locale argument of `xcb_utf8_to_compound_text`; on XLC failure fall back to raw UTF-8 to keep ASCII safe. `main()` calls `xcb_compound_text_init()` first
11. **Local X server live keymap verified with `xmodmap -pke`** (US, 2026-09-12): q=24…p=33, a=38…l=46, `'`=48, z=52…m=58, `=21`, space=65, BS=22, Tab=23, Return=36, Del=119, ←=113. Routing gate `im-hukiime-xim.c:438` for BS/Space/Del/Return/ESC: `!(chinese_mode && composing)` → forward back to the app — **after commit (composing=false) these keys already belong to the app's editing**, not a bug

---

## Coding Guidelines

**Think Before Coding** — state assumptions explicitly, ask when uncertain, present options before choosing

**Simplicity First** — only implement what was asked, no speculative abstractions

**Surgical Changes** — touch only what's needed, preserve existing style

**Goal-Driven** — verify with `cargo build`/`make` after each change, outline plan for multi-step tasks
