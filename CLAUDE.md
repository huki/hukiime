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
│   └── gtk-immodule/        # GTK3 IM module (C)
│       ├── im-hukiime.c
│       └── Makefile
```

---

## Architecture

### Data Flow

```
App (GTK3/Edge)              App (foot/ghostty/GTK4)
    ↓ GTK_IM_MODULE=hukiime      ↓ GTK_IM_MODULE=wayland → zwp_text_input_v3
im-hukiime.so               Hyprland Compositor
    ↓ Unix socket                ↓ zwp_input_method_v2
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

**Daemon → Client (ServerMessage):**
- `Commit { text }` — send text to app
- `Preedit { text }` — update composition area
- `ShowCandidates { candidates }` — show candidate list
- `ModeChanged { chinese }` — mode switch notification
- `DeleteSurrounding { offset, nchars }` — delete surrounding text (offset<0=Backspace, offset=0=Delete)
- `Reset` — clear composition buffer
- `None` — do nothing

---

## Key Design Decisions

### Sidecar (dayi3.toml)

```toml
[mode]
mode_key = "="

[selection]
selkeys = ["'", "[", "]", "-", "\\", "\"", "{", "}", "_"]
space_is_index0 = true

[commit]
auto_commit_single = true
auto_full_up = true

[switching]
style = "standalone"
toggle_key = "shift"
default_chinese = true
```

### Dayi 3-key Special Behaviors

1. **Extended mode**: `=` key enters extended mode, selkeys stop intercepting
2. **Ambiguity**: candidates exist AND longer prefix exists → wait, Space confirms sequence
3. **Implicit selection**: when candidate window open, pressing a root key auto-selects first candidate, that key starts next character
4. **selkey/root conflict**: `'` is both selkey(index 1) and root key (號), selkey takes priority

### ImeEngine State Machine

```
Idle → Composing → Ambiguous ⇄ CandidateOpen → Idle
Any state + ESC → Idle
```

### Wayland Adapter Key Routing Rules

The adapter decides what to forward vs send to daemon **before** anything else:

```
Has Ctrl or Alt            → forward directly (virtual keyboard)
Shift key alone (42/54)    → send to daemon (mode switch)
English mode               → forward directly (system handles case/symbols)
Chinese mode + composing   → send to daemon
Chinese mode + not composing + non-root key → forward directly
Chinese mode + root/selkey/control keys → send to daemon
```

This means: uppercase letters, symbols, Ctrl/Alt combos never go through daemon.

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

### ghostty Setup

```
# ~/.local/share/applications/com.mitchellh.ghostty.desktop
Exec=env GTK_IM_MODULE=wayland ghostty
```
Filename must exactly match `/usr/share/applications/com.mitchellh.ghostty.desktop` to override.

---

## Running

```bash
# Terminal 1
cargo run -p hukiime-cli --bin hukiimed -- \
  crates/cin-parser/tests/data/dayi3.cin \
  crates/sidecar/tests/data/dayi3.toml

# Terminal 2
cargo run -p hukiime-cli --bin hukiime-wayland

# GTK3 apps
GTK_IM_MODULE=hukiime microsoft-edge

# Install GTK3 module
cd crates/gtk-immodule
make && sudo install -m 755 im-hukiime.so \
  /usr/lib/x86_64-linux-gnu/gtk-3.0/3.0.0/immodules/
sudo /usr/lib/x86_64-linux-gnu/libgtk-3-0/gtk-query-immodules-3.0 --update-cache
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
- [x] zwp_input_method_v2 (foot/ghostty native Wayland)
- [x] Implicit selection (CommitAndCompose)
- [x] Shift toggle zh/en mode
- [x] Backspace/Delete (via zwp_virtual_keyboard_v1)
- [x] Arrow keys / Tab / Home / End forwarding
- [x] Enter key passthrough
- [x] Candidate window Wayland (zwp_input_popup_surface_v2 + cairo)
- [x] Candidate window GTK3 (GtkWindow popup)
- [x] ghostty support
- [x] Edge support
- [x] Ctrl/Alt combos passthrough
- [x] Shift+symbol correct mapping (linux_keycode_to_char with shift param)
- [x] composing/chinese_mode state tracking in Wayland adapter
- [x] English mode: all keys forward directly

### Short Term (needs verification after next test session)
- [ ] Ctrl+V still sends `v` — needs investigation
- [ ] Verify: Shift+letter uppercase works correctly
- [ ] Verify: Shift+symbol (+, !, @ etc.) works in both modes
- [ ] Verify: Enter in Chinese mode (with/without buffer)
- [ ] cursor rectangle (candidate window follows input cursor)
- [ ] systemd user service auto-start
- [ ] page up/down for candidates > 10

### Medium Term
- [ ] Qt IM module
- [ ] User dictionary
- [ ] xkbcommon integration (currently hardcoded US keyboard layout)
- [ ] GTK3 candidate window follows cursor

### Long Term
- [ ] Chewing (注音) integration (`ChewingEngine: ImeEngine`)
- [ ] Windows TSF / macOS IMKit / iOS / Android

---

## Known Issues

1. **Candidate window position**: fixed at screen bottom center, doesn't follow cursor
2. **Edge instability**: `GTK_IM_MODULE=hukiime microsoft-edge` occasionally unstable
3. **Keyboard layout**: hardcoded US keyboard evdev mapping
4. **Ctrl+V**: sends `v` instead of pasting (under investigation)

---

## Environment

- OS: Debian GNU/Linux forky/sid
- WM: Hyprland 0.54.3
- Rust: 1.93.1 / GTK3: 3.24.52
- ghostty: 1.1.3-dev (GTK4 + libadwaita)

---

## Notes for Claude Code

1. After changing C (`im-hukiime.c`): `make && sudo install` + update immodules cache
2. After changing Rust: `cargo build` to verify before continuing
3. Testing: start `hukiimed` first, then `hukiime-wayland` (separate terminals)
4. Socket path: `/run/user/1000/hukiime.sock`
5. Use `hukiime-test` for socket-layer integration tests (no GUI needed)
6. Wayland keycode = evdev code (**do NOT subtract 8**)
7. Hyprland `done` event has no serial parameter
8. Before Python replace: `print('found:', old in content)` to verify
9. Avoid `sed -i 'Na\...'` inside macros — use Python replace instead
10. `delete_surrounding_text` doesn't work for terminals — use virtual keyboard keycodes
11. Key routing decision happens in Wayland adapter BEFORE sending to daemon

---

## Coding Guidelines

**Think Before Coding** — state assumptions explicitly, ask when uncertain, present options before choosing

**Simplicity First** — only implement what was asked, no speculative abstractions

**Surgical Changes** — touch only what's needed, preserve existing style

**Goal-Driven** — verify with `cargo build`/`make` after each change, outline plan for multi-step tasks
