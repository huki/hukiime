# XIM Adapter Technical Plan (M1)

> Goal: add a `hukiime-xim` adapter so X11/XWayland apps (Wine, xterm, GTK3/Qt4 and other non-Wayland environments) can connect to `hukiimed` via the standard XIM protocol.
>
> **Positioning**: the fourth parallel adapter (peer with GTK3 / Qt6 / Wayland), with **zero changes** to daemon / ime-core / existing adapters.
>
> **Reference implementation**: fcitx5 5.1.21 `src/frontend/xim/` (723 lines + 60-line header, raw XCB). gcin is **not** a server reference (gcin uses a custom wire protocol + random seed, not standard XIM — see the discussion record in `AGENTS.md`).
>
> Last updated: 2026-09-12

## 1. Architecture

```
X11 app ──XOpenIM()──→ [XIM wire] ──hukiime-xim (adapter, this plan)──[Unix socket, B36 reply-marker]──hukiimed
                                                                               ↑
                               (daemon / ime-core / B20 per-client / B28 hot reload / B35 shared mode all take effect automatically)
                               (the GTK3 / Qt6 / Wayland adapters are unaffected)
```

Adapter-side responsibilities:
1. XIM server registration (the equivalent of `XCreateIMServer`), advertising "I am @im=hukiime" to the X server.
2. Receive the app's IC lifecycle events → map to `ClientMessage` (`Activate`/`Deactivate`/`Reset`/`KeyEvent`...) and send to the daemon.
3. Receive the daemon's `ServerMessage` (`Commit`/`Preedit`/`ShowCandidates`/`ModeChanged`/`Config`...) → feed back to the app via the XIM wire's `XIM_COMMIT`/`XIM_PREEDIT_DRAW`/a self-drawn candidate window.
4. Draw its own candidate window (X11 window + cairo, borrowing the structure of GTK3 `im-hukiime.c:candidate_window_*`).

**Not doing** (deliberately scoped out):
- No "private protocol" (the gcin path, closed ecosystem, not necessary — see above).
- No solo-shift mode toggle (the push model cannot receive a "lone Shift release", physically impossible; the XIM side only supports `Ctrl+Space`).
- No XCB_XIM_STATUS_AREA (status window) — reconsider in M2.

## 2. Language choice: C (not Rust FFI)

| Option | Pros | Cons | Verdict |
|---|---|---|---|
| **C + Xlib + IMdkit** (used by fcitx5/gcin) | The XIM server C API is complete, headers are standard; Debian has `libx11-dev` `libxi-dev` `libxkbcommon-dev`; can link the existing IMdkit bundle directly (gcin/Ime both bundle it) | Different language from the hukiime main body (Rust); needs a standalone Makefile | ✅ **chosen** |
| Rust + `x11rb` FFI | Consistent with the main body | `x11rb` 0.14 has no XIM server binding (client only); the server API would require hand-rolling FFI over `libxi18n.so`, and the IMdkit server-side C has no Rust wrapper | ❌ |
| Rust + `x11` crate FFI wrapping Xlib | Consistent language | Same FFI workload + cross-language memory management (C strings, `XIMFilterProc` callback) | ❌ (not in M1) |

Rationale: the XIM wire server-side API is the C-only IMdkit bundle (`libxi18n.so` + `XCreateIMServer` etc.), so C links most easily and can borrow gcin/fcitx5's headers and patterns. The adapter is essentially a thin layer (socket bridge + X11 window); C is small, has few dependencies (`libx11` `libxi` `libxkbcommon` `libcairo` `pcre2` or none), and is **the same language as `im-hukiime.c` (GTK3 adapter)**, so it can share candidate-window layout logic (X11/Cairo are common).

**Not included in the Cargo workspace** (same as the GTK3/Qt6 adapters, built independently: `make` / `cmake`).

## 3. File structure

```
crates/xim-immodule/                    # peer with gtk-immodule/ qt-immodule/
├── Makefile                            # cc -shared -o libhukiime-xim.so *.c `pkg-config --cflags --libs x11 xi xkbcommon cairo`
├── im-hukiime-xim.c                    # main file: XIM server + IC + callback + socket bridge + candidate window
├── hukiime-xim.h                       # shared typedefs / constants
├── xim-server.c                        # (optional) XCreateIMServer + XIMFilterProc implementation
├── xim-ic.c                            # (optional) InputContext lifecycle + forward/commit/preedit
├── xim-candidate.c                     # (optional) self-drawn candidate window (X11 + cairo)
└── hukiime-xim.imconfig                # im-config data file (so `im-config -m` recognizes it)
```

> A single `im-hukiime-xim.c` (~800-1200 lines) is also acceptable, consistent with the GTK3 single-file convention; if splitting, the 3 .c files above are more reasonable. Recommend starting with a single file.

`~/.config/systemd/user/hukiime-xim.service` (new):
```ini
[Unit]
Description=hukiime X11 XIM adapter
After=hukiimed.service

[Service]
Environment=GTK_IM_MODULE=hukiime
ExecStart=/usr/lib/hukiime/hukiime-xim
Restart=on-failure

[Install]
WantedBy=default.target
```

`/etc/xdg/hukiime/` (new, im-config data):
- `hukiime-xim.anthology` — im-config registry
- `hukiime-xim.imconfig` — `Index=1; Name=hukiime; Type=xim;`

## 4. Function mapping (fcitx5 → hukiime-xim)

> The "fcitx5 location" column gives line numbers in `/tmp/opencode/fcitx5-5.1.21/src/frontend/xim/xim.cpp` for structural reference during implementation.

| # | What hukiime-xim must do | fcitx5 counterpart (`xim.cpp`) | Existing hukiime code it can borrow | Notes |
|---|---|---|---|---|
| 1 | XIM server registration: connect the X display, `XCreateIMServer(XIMFilterProc)`, declare `XNDefaultStyle` (`XIMPreeditPosition` + `XIMStatusArea`), `XNCoreStyles` (`XIMPreeditCallbacks` + `XIMStatusNothing`), `XNLocaleName`, `XNFilterMask = KeyPressMask\|KeyReleaseMask`, `XNEncoding = COMPOUND_TEXT\|UTF8_STRING` | `XIMServer` ctor line 136-186 (`xcb_im_create`); `style_array[]` line 61-88 | none — brand new | Declare both the `Position` (OnTheSpot) **and** `Callbacks` (self-drawn window) style groups, so the app can choose |
| 2 | Receive IC created (`XIM_CB_CREATE_IC`) → open a socket to `hukiimed` + send `Activate` | `XCB_XIM_CREATE_IC` branch line 597-605 | `SocketClient::connect()` (near `hukiime-wayland/src/lib.rs:100`); GTK3 `im-hukiime.c`'s `sock_connect` | one socket connection per IC (B20 per-client takes effect automatically) |
| 3 | Receive IC disconnect (`XIM_CB_DISCONNECT`) → send `Deactivate` + close the socket | `XCB_XIM_DISCONNECT` line 574-577 | GTK3 `focus_out` path (80ms debounce) | B2 `reset_composition` is already handled daemon-side |
| 4 | Receive SetICValues (cursor position update) → **do NOT send to the daemon for now** (XIM has no such request), only record the spot internally for candidate-window positioning | `XCB_XIM_SET_IC_VALUES` line 609-612 | none | fcitx5 only calls `updateCursorLocation`; hukiime likewise only updates locally |
| 5 | **Forward the key to the app**: use `XmbLookupString` or `XSendEvent` to wrap keycode+state into an `XKeyEvent` and feed it back to the client | `forwardKeyImpl` line 426-459 (`xcb_im_forward_event`) | none — brand new | X11 version: `XSendEvent(client, False, ...)` + `XSync`; borrow the Wayland `pending_forward` state concept |
| 6 | **Preedit display (Position)**: use `XmbTextLookupString` to send the preedit string + feedback (underline/caret) to the app to draw into its window | `updatePreeditImpl` line 460-543 | the `ime-core` `preedit()` method (already exists, `TableEngine::format_preedit`) | fcitx5 uses `xcb_im_preedit_draw_callback`; the standard X version uses `XmbTextLookupString` + an `XLookupFeedback` array (underline/reverse) |
| 7 | **Preedit display (Callbacks, self-drawn window)**: the XIM side draws its own X window + cairo renders CJK + underline + caret | the `XIM_CB_PREEDIT_DRAW` path (fcitx5 delegates it to the UI module) | the cairo layout logic in `im-hukiime.c:candidate_window_*` (line height/font/baseline) | M1 does Position first; the Callbacks window in M2 |
| 8 | **Commit**: use `XmbLookupString` to send the final text to the app | `commitStringImpl` line 405-423 (`xcb_im_commit_string`) | the daemon-side `ServerMessage::Commit` already exists | borrow the GTK3 `handle_response` `commit` branch |
| 9 | **Candidate window (self-drawn)**: a new X11 window (override-redirect), cairo draws the list (selkey + candidate chars, first slot ␣ or selkey0 per `space_is_index0`), follows the cursor, mouse click → sends back `KeyEvent(selkey)` | fcitx5 does **not** (delegates to the UI module) → borrow gcin `xcim-client` or fcitx5 `modules/xim-ui`'s candidate window | `im-hukiime.c:candidate_window_add_row` + `candidate_window_position` + `candidate_window_show` (B34's vertical list); the pagination logic in `hukiime-wayland/src/lib.rs:233 CandidateWindow` | X11 version uses `XCreateWindow(OverrideRedirect)` + `cairo_xlib_surface_create`; borrow B34's layout math |
| 10 | **Mode switching**: detect `Ctrl+Space` (in the KeyPress event, state contains CtrlMask) → send `SetChineseMode { chinese: <toggle> }` | fcitx5 goes through fcitx core's mode key | `switching::detect_switch` (B35 made it a pure function); the daemon-side `ServerMessage::ModeChanged` push | borrow the Wayland adapter's `ctrl_held && is_space` branch |
| 11 | **Engine switching**: detect `Ctrl+Shift` (KeyPress, CtrlMask+ShiftMask) → send `NextEngine` | — | `crates/hukiime-socket/src/server.rs:184`; Wayland `ctrl_held && is_shift` branch | |
| 12 | **Key event routing** (the XIM-side version, the X11 counterpart to Wayland's 14 branches): | | the Wayland adapter `hukiime-wayland/src/lib.rs:630-805` 14 branches as the blueprint | |
| 12a | Ctrl/Alt combo (not Ctrl+Space / Ctrl+Shift) → **forward** (`XSendEvent`) | Wayland `ctrl_held \|\| alt_held` branch | | |
| 12b | **Lone Shift tap** → **do not send** (XIM cannot receive it, just forward) | Wayland sends to daemon; XIM **changed to forward** | — | behavior difference, must be documented |
| 12c | English mode + any key → forward | Wayland `!chinese_mode` branch | | |
| 12d | Chinese mode + root/selkey → **send to daemon** `KeyEvent { key, modifiers }` | Wayland Chinese-mode branch | borrow the B25/B29/B30 engine-side logic (daemon already handles it) | |
| 12e | Chinese mode + control key (BS/Enter/ESC/Del/Space) + **composing** → send to daemon; `composing` test = local `preedit_started == true` | Wayland `composing` flag | borrow Wayland's `state.composing` flag | |
| 12f | PgUp / PgDn → send `PageUp`/`PageDown` (B20 pagination) | Wayland `keycode 104/109` branch | | |
| 12g | Others (arrows/Tab/Caps...) → forward | Wayland `forwarded_keys` branch | | |
| 13 | **Sticky routing**: decide routing (forward or daemon) at KeyPress and store in a HashSet, KeyRelease follows the same routing (borrow Wayland) | Wayland `forwarded_keys: HashSet<u32>` line 556 | copy directly | prevents a KeyRelease taking a different path and corrupting the app-side state |
| 14 | **Auto-repeat detection**: the client may or may not open `XkbSetDetectableAutoRepeat`; hukiime-xim must **only send the initial press** (consistent with the Wayland daemon only receiving the initial press) | fcitx5 `updateAutoRepeatState` line 364-402 (timestamp + last_release test) | Wayland `keys_down: HashSet<u32>` | borrow fcitx5's timestamp logic, simpler than Wayland (X gives the `time` field directly) |
| 15 | **Socket batch reading**: the B36 reply-marker protocol (`Reply` first line / push / `None` sentinel) | none (hukiime custom) | `SocketClient::send/read_reply/drain_pushes` (`hukiime-wayland/src/lib.rs:143-230`) | **recommend extracting a crate** `hukiime-socket-client` (a Rust version already exists, the C version must be written itself) — or just rewrite in C (`read_line` + `read_batch` + `drain_pushes` ~60 C lines) |
| 16 | **Daemon proactive push** (B35 shared mode flip / B28 hot reload) → the adapter must `drain_pushes` and apply | none | the same `drain_pushes` | borrow B36's verified wire format |
| 17 | **Socket reconnect**: lazy reconnect after a daemon restart + re-sync `Config` per `Activate` | none | `SocketClient::reconnect` (`hukiime-wayland/src/lib.rs:221-230`) | |
| 18 | **Keysym translation** (X keycode → char): the X side uses xkbcommon `xkb_state_key_get_one_sym`, one more layer than Wayland's evdev mapping | fcitx5 `XCB_XIM_FORWARD_EVENT` line 613-665 (`xkb_state_update_mask` + `xkb_state_key_get_one_sym`) | Wayland `linux_keycode_to_char` is evdev→char; the X side switches to xkbcommon; **both must be kept** (the Wayland adapter is untouched) | X-side `XkbKeyCode → keysym`, then `keysym → Rust char` (borrow fcitx5 line 638-644 pattern) |
| 19 | **Compound Text encoding**: when sending commit/preedit to the app, choose per the client's declared encoding (COMPOUND_TEXT vs UTF8_STRING) | fcitx5 `commitStringImpl` line 409-417 (`useUtf8_` test + `xcb_utf8_to_compound_text`) | none — brand new | borrow fcitx5 line 522-536's utf8 ↔ compound switching |
| 20 | **Multiple X servers**: one hukiime-xim instance per X display (fcitx5 uses a `servers_` map by name) | fcitx5 `XIMModule` line 52 `servers_` map | none — brand new | multi-monitor scenario; when X11/XWayland coexist, each goes its own |
| 21 | **im-config registration**: `hukiime-xim.imconfig` + `hukiime-xim.anthology` so `im-config -m hukiime` is selectable | — | reference the GTK3 `gtkimmodules.anthology` format | |
| 22 | **systemd user service**: `hukiime-xim.service` (After=hukiimed) | — | borrow `hukiime-wayland.service`'s `ExecStopPost=/bin/sleep 0.5` (Known Issue #2) | |

## 5. M1 scope (do these first)

**Must do** (#1–#6, #8–#13, #15–#18, #21–#22):
- XIM server registration + two style-group declarations
- IC lifecycle (activate/deactivate)
- Key routing (the 14-branch X11 version) + sticky routing + auto-repeat
- Preedit Position (drawn into the app's window)
- Commit
- Self-drawn candidate window (X11 window + cairo, borrow B34's layout)
- Mode / Engine switching (Ctrl+Space / Ctrl+Shift)
- B36 reply-marker socket batch (C rewrite ~60 lines)
- im-config + systemd

**Not in M1** (M2 or skipped):
- #7 Preedit Callbacks self-drawn window (most apps support Position; the fallback window is made only when needed)
- #21 status window (XCB_XIM_STATUS_AREA)

## 6. Risk list

| # | Risk | Mitigation | Impact |
|---|---|---|---|
| R1 | **The XIM server C API is not a public standard** (the IMdkit bundle is internal to X, Debian does not package it) | bundle it yourself (gcin/Ime/xim-tools all do this), or use the `xcb-imdkit` header (Debian has `xcb-imdkit-dev`) | Medium: +50-100 lines of C maintenance cost |
| R2 | **CJK char width/baseline for Compound Text encoding** | borrow `im-hukiime.c`'s cairo layout (line height 1.4×font, CJK char width = font size) | Low |
| R3 | **xkbcommon's keysym translation differs from evdev** (e.g. dead keys) | M1 uses the US keyboard + simple keysyms; dead keys (`XK_dgrave` etc.) in M2 | Low (Trad. Chinese users have a low dead-key rate) |
| R4 | **Wine/XWayland apps may not declare XNPreeditPosition** (only declare `XNPreeditCallbacks`) → with M1 not doing Callbacks, such apps have no visible preedit | detect the negotiated style; if only Callbacks, then "do not draw preedit, only commit text" (degraded but not broken) | Medium: such apps have a worse but usable experience |
| R5 | **The XIM side cannot receive a lone Shift release** (push model limitation) | the docs state the XIM side only supports Ctrl+Space for mode switching; GTK3/Qt6/Wayland still support solo-shift | Low (UX difference, not a break) |
| R6 | **Candidate window z-order contention with the Wayland compositor** (an X11 override-redirect window may be hidden under Wayland) | M1 only in X11 environments (start only when `$WAYLAND_DISPLAY` is empty); XWayland apps' candidate windows are managed by the X server itself | Low |
| R7 | **Multiple daemon sockets coexisting** (GTK/Qt/Wayland/XIM all connect to the daemon at once) | B20 per-client handles it automatically; the XIM side has one socket connection per IC, same as the GTK3 model | Low |
| R8 | **fcitx5's XCB API is not exactly the same as the Xlib API** (fcitx5 uses `xcb_im_*`, we use the `XIM_*` Xlib version) | copy the structure, swap the API to the Xlib standard (`XCreateIC`/`XSetICValues`/`XmbLookupString`); the opcodes are the same | Medium: different API names, same logic |
| R9 | **C ↔ Rust cross-language batch protocol details** (`None` sentinel, `Reply` marker) | borrow B36's verified wire format; the C side's `read_line`+`read_batch` is ~60 lines; **add a unit test** doing a byte-level comparison across C/Rust (borrow the testing approach in `hukiime-socket`'s two wire-format tests) | Low |
| R10 | **The X event loop must interleave with socket reading** (must not block on either) | `select()` / `poll()` watching the X fd + socket fd simultaneously; or split into two threads (socket thread + X main loop thread) | Medium: M1 recommends single thread + `select` (borrow fcitx5's event-loop pattern beyond `XImLogFunc`) |

## 7. Acceptance criteria

- [ ] `XMODIFIERS=@im=hukiime gtk3-app` (gtkwave / gedit) can type Dayi Chinese
- [ ] `XMODIFIERS=@im=hukiime xterm` can type Chinese (xterm declares Position)
- [ ] `XMODIFIERS=@im=hukiime xterm` (if xterm only declares Callbacks) → text commits successfully, preedit not drawn (R4 degradation)
- [ ] `Ctrl+Space` toggles zh/en, the app receives the correct text
- [ ] `Ctrl+Shift` switches the engine, the app receives `EngineChanged`
- [ ] The candidate window (a 10-candidate vertical list) follows the cursor, a mouse selkey can select
- [ ] `=` enters extend mode and typing `=-`/`=--` produces the correct candidates (B25/B30 take effect on the XIM side)
- [ ] B28 hot reload (edit `.cin` without changing the daemon) takes effect on the XIM app instantly
- [ ] B35 shared mode (tray flips zh/en) takes effect on the XIM app instantly
- [ ] On the same desktop opening a GTK3 app + an XIM app at once, both buffers are independent (B20)
- [ ] Stable for 5 minutes (no X server disconnect, no socket disconnect)

## 8. Rough effort estimate

| Subtask | Lines | Days |
|---|---|---|
| XIM server registration + IC lifecycle | ~150 | 0.5 |
| Key routing 14 branches + sticky + auto-repeat | ~200 | 1 |
| Preedit Position + Commit | ~100 | 0.5 |
| Self-drawn candidate window (cairo) | ~250 | 1 |
| Mode/Engine switching + socket batch | ~100 | 0.5 |
| im-config + systemd + Makefile | ~50 | 0.25 |
| Bug-fix + edge cases + tests | ~100 | 1 |
| **Total** | **~950 lines of C** | **~5 days** |

Higher than the GTK3/Qt6 adapters (those two borrow the framework to draw the UI; XIM self-draws a cairo window + the X event loop), lower than the Wayland adapter (Wayland already has the popup spec + the zwp protocol; XIM must handle the X window + event loop itself).

## 9. Not doing / skipping (explicitly stated)

- **No private protocol** (the gcin path — closed ecosystem, an X11 app would have to relink gcin's lib to use it, unavailable to Wine/XWayland/hand-written apps)
- **No solo-shift toggle** (the push model physically cannot receive it)
- **No X11-only C port via Rust FFI** (not using Rust FFI — the X server API is C-only, the IMdkit server has no Rust binding, C linking is most straightforward)
- **No Preedit Callbacks self-drawn window** (in M2 if needed)
- **No XCB_XIM_STATUS_AREA** (status window, secondary UX)

---

*This plan document can serve as the implementation blueprint. During implementation, recommend checking off items against the §7 acceptance criteria; for each completed §4 row, add one `[x]` progress entry to `STATUS.md`.*
