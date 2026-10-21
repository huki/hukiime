# Development Status Tracker

Last updated: 2026-10-14 (rewritten in ASD-STE100; KI-6 fixed — the shared engine index;
branch `macos-imkit` merged into `master`)

This file tracks **progress** only. The status marks are:

| Mark | Meaning |
|---|---|
| `[ ]` | not started |
| `[~]` | in progress |
| `[x]` | done |
| `[!]` | shelved (a reason is given) |

The full write-up of each bug (Problem / Cause / Fix / Test) is in `AGENTS.md`, section 8. The B
numbers are the same in both files.

---

## 1. Fix Tracking

### High priority

| ID | Item | Status | Fix |
|---|---|---|---|
| B1 | `crate::PORT` was not defined. The Windows build failed. | [x] | Added `pub const PORT: u16 = 51423;` to `lib.rs`. The Linux build is verified. |
| B2 | Losing and regaining focus, or a mode switch, did not clear the page state. An old candidate was committed. | [x] | `ServerState::reset_composition()` now runs at all 3 sites. |
| B3 | At page > 0, an out-of-range selkey committed the wrong candidate. | [x] | The daemon returns `None` and ignores the key. |
| B4 | The Composing state took the selkey/root conflict key for selection. | [x] | The `handle_composing` selkey branch now tries extension with `is_valid_prefix` first. Added 2 ime-core unit tests (the B4 case + the selkey case with no extension). 16/16 pass. |
| B5 | Qt6 sent a NUL byte for Ctrl+Space instead of `SetChineseMode`. | [x] | Ctrl+Space now sends `set_chinese_mode`. Added the `mode_changed` branch. The first candidate slot follows `space_is_index0` (␣ or selkey 0). The C++ build passes. |
| B6 | The Wayland adapter had no socket reconnect. | [x] | `SocketClient` gained `reconnect()`. A write failure reconnects and retries. The pending loop connects lazily. After a reconnect, each `Activate` re-syncs Config. |
| B24 | In extend mode (a buffer that starts with `=`), a selkey could not select a candidate. The buffer was cleared. | [x] | ime-core removed the `!in_extend_mode()` conditions in `handle_ambiguous()` and `handle_composing()`, and removed the unused `in_extend_mode()`. An out-of-range selkey now extends when possible; otherwise the key is taken and the buffer stays. `=1`/`=2`/`=3`/`=8` + `'`/`[`/`]`/`-`/`"` now reach candidates. Added 2 unit tests. ime-core 20/20; the workspace build and tests pass. |
| B25 | `=--` was not typable. In the Ambiguous state, selection came before extension. | [x] | `=-` has 10 candidates. The second `-` (selkey 3 → abs 4) landed inside those 10, so it selected and committed the 5th candidate and could not extend to `=--`. `handle_ambiguous()` put selection before extension, the opposite of `handle_composing()` (B4: extension first). Fix: extend first; select only when the key is not a valid extension; otherwise take the key and keep the buffer. This matches B4. `=-` + `-` now extends to `=--`; `=-` + `'` still selects. Added 2 unit tests. ime-core 22/22; the workspace build and tests pass. |
| B26 | Android: `=-` did not work at all with a physical keyboard. | [x] | `HukiimeIME.handleKey` did a page-aware commit intercept for any selkey whenever `candidates` was not empty, so the key never reached the engine. `=` (candidates `[區]`) + `-` (selkey 3 → abs 4) was out of range, so the key was lost and `=-` was unreachable. Fix: `ImeEngine` gained `can_extend(key)`. It looks at the buffer only and changes no state; it repeats the `is_valid_prefix` checks from `handle_composing`/`handle_ambiguous`. The Kotlin intercept condition is now `candidates.isNotEmpty() && !eng.canExtend(key)`, so every extendable key goes back to the engine. Added the JNI `canExtend`, `RustEngine.canExtend`, and 2 ime-core unit tests. ime-core 24/24; the workspace passes. The touch path is fixed the same way. |
| B27 | Android: at page > 0, a root key or selkey was taken for a candidate commit. A new sequence could not start. | [x] | Same root cause as B26. The B26 `canExtend` check also covers page > 0. At page > 0, `abs = page*10 + idx` always lands inside the candidate range (the B3 class of wrong commit). Now every extendable key at page > 0 goes to the engine first, to extend or to start a new sequence. Only a true selection key commits. |
| B28 | `hukiimed` needed a restart after a `.cin`/`.toml`/`engines.toml` change. | [x] | `ServerState` now holds `RwLock<Option<Vec<EngineSlot>>>` with a version (`install()`/`snapshot()`/`defaults()`). `ClientState::reload()` compares the version on each read (the 500 ms `RELOAD_POLL`). If it is behind, it rebuilds the engine, keeps this client's zh/en mode and engine index, and commits the leftover buffer first. The server pushes `commit` + `engine_changed` + `config` on its own, with no disconnect. `hukiimed.rs` adds a `watch_config` polling task (1 s, `fs::metadata` mtime + length, no new dependency) that runs `load_slots()` → `install()`. A failed reload keeps the old bank and tries again in the next round. `socket_path()` now honors the `HUKIIME_SOCKET` override. The workspace build and tests pass, plus an isolated-daemon live test: the client received `commit a` + `engine_changed 二版` + `config 二版` without disconnecting. |
| B29 | Chinese mode: after a word with 11 or more candidates went to page 2, `=` + a letter, digit, or symbol gave no `=X` extension. The `=` was lost. | [x] | Root cause: that word (for example `x`, 12 candidates) is in the **Ambiguous** state, and `handle_ambiguous` had no mode-key implicit-selection branch. `=` is not a selkey, so it fell through to the buffer push. `x=` is not a valid entry, so `do_reset()` lost the key and `=1`/`=a` were not typable. `handle_candidate_open` already had this branch; `handle_ambiguous` did not. Fix: added the mode-key implicit-selection branch before the selkey branch in `handle_ambiguous` (commit candidate 1 + start a new buffer). This matches `handle_candidate_open`. Android (JNI) and the daemon share this engine, so both are fixed. Added the unit test `test_ambiguous_mode_key_implicit_selection` (`x` with 12 candidates → `=` returns `CommitAndCompose`, buffer = `['=']`). ime-core 25/25; the workspace build and tests pass. |
| B30 | `==` and `===` showed only 區 instead of the real candidates for that word. | [x] | Root cause: the B29 branch fired on `!candidates.is_empty()` alone, with no extension check. When `=` was Ambiguous (candidate 區 + the longer `==`), a second `=` took the "commit 區 + start a new `=`" path instead of extending to `==` (10 candidates: ┼ ＝ …). Fix: the B29 guard gained `&& !can_extend(key)`. When the mode key is itself a valid extension, the code does not select; the normal buffer push extends the word. `handle_candidate_open` is unchanged (`can_extend` is always false in that state, so a guard there would do nothing). Added the unit test `test_mode_key_extends_same_word` (`=` → `==` → `===` each return 10 real candidates, not 區). ime-core 26/26; the workspace build and tests pass; clippy shows only the pre-existing `collapsible_if`. |
| B31 | Android touch keyboard: on the symbol page, `=` could not extend. Entering the page changed the mode to English. | [x] | Root cause: the 1/2 key first ran the zh/EN toggle, so `chinese_mode` became false. Every key on the symbol page then took the English path, and `=` committed directly. Fix: `DayiKeyboardView` removed the `symAutoSwitchedToEn` field. KEY_SYM now only runs `symPage = !symPage`, and `chinese_mode` does not change. Shifted symbols (`!`, `@`, …) still commit directly through the `shiftedSymbols` path. The physical keyboard is not affected. |
| B32 | Qt6 Shift detection: (1) the first Shift release after focus was dropped, so the mode did not change (Known Issue #5). (2) A combo (Shift+A×N) release was judged to be a lone Shift and changed the mode again. | [x] | `HukiimeInputContext` gained a `QTimer` (350 ms) and the flags `m_tap_pending`/`m_sent_after_arm`. The code arms on press. Any non-Shift key press marks a combo and stops the timer. The release always clears `m_tap_pending` and sends the sentinel only when no combo happened. The timer covers a missing release. The release path and the timer path share one gate, so the sentinel is never sent twice. The C++ build passes, and a qterminal live test shows a lone tap changing the mode and a combo not changing it. |
| B33 | The Qt6 candidate window was one line of text, fixed at the bottom-center of the screen. | [x] | It is now a **vertical candidate list** (one row per candidate: the selkey label + the candidate text; the first slot is ␣ per `space_is_index0`) and it **follows the cursor**. `cursorAnchorGlobal()` calls `QWidget::inputMethodQuery(Qt::ImCursorRectangle)` (a public virtual function; each editor widget returns the real cursor rectangle) and then `mapToGlobal`. With no widget, the window goes below the main screen. The window prefers the space below the cursor, flips above on overflow, and clamps to `availableGeometry`. `showCandidates(QStringList)` rebuilds its layout each time. The C++ build passes, and a minimal Qt6 app live test confirms it. The first version anchored at the widget's bottom-left, so the candidates always landed at the start of the line; the fix switched to `inputMethodQuery`. Pitfall: `QT_PLUGIN_PATH` must point to the parent directory that contains `platforminputcontexts/`, or Qt quietly uses the old system .so. |

### Medium priority

| ID | Item | Status | Fix |
|---|---|---|---|
| B7 | The Alt style did not classify a lone Alt press. | [x] | Removed the `ToggleKey::Alt` option (YAGNI). No adapter ever wired it, and wiring it needs 3 languages. Supported toggles are now `shift` / `ctrl+space`. |
| B8 | The engine did not treat `'\x00'` (the sentinel) as a special case. | [x] | It is absorbed at the `TableEngine::process_key()` entry. Added 2 ime-core unit tests. |
| B9 | English mode committed the vertical-tab character as text. | [x] | The catch-all returns `None` for `is_ascii_control()`. |
| B10 | `SetChineseMode` with the same value still cleared the buffer. | [x] | `switching.rs` returns `Passthrough` (does nothing) for the same value. Added 3 unit tests. |
| B11 | The selkey index formula was duplicated in 4 places. | [x] | Extracted `sidecar::abs_index()`. The Kotlin side gained a mirror note. |
| B12 | `hukiime-socket` had unnecessary dependencies. | [x] | `cin-parser` moved to `[dev-dependencies]` (tests only). `libc` moved to `[target.'cfg(unix)'.dependencies]`. |
| B13 | `load_slots` ignored toml parse errors. | [x] | engines.toml is the only authoritative source, so a parse error now stops with an error. An empty file or an all-entries-failed case also stops with an error. There is no more silent fallback to the CLI arguments. |
| B14 | `hukiime-ctl`: a duplicate `add` and leftover files from `remove`. | [x] | `add` detects an already-registered path and stops with a hint to remove it first. `remove` deletes only files inside the tables dir that no other engine uses. The original .cin is never touched. |
| B15 | `eprintln!` candidate logging in the production path. | [x] | Removed the two ShowCandidates dumps. The connection/parse operational logs stay. |
| B16 | Unused config: `maxkey` / `auto_full_up` / `endkeys`. | [x] | All three were parsed but never used. Removed the fields, the parsing, and the wiring. The `%maxkey`/`%endkey` directives are now ignored. Existing toml keys still parse (serde ignores unknown keys by default). |
| B17 | Android JNI double-release risk. | [x] | The Rust side records released pointers in `FREED`, which makes destroy idempotent. Kotlin `RustEngine` is now `AutoCloseable`, with a `Cleaner` (holder pattern) as a GC backstop and `CleanerHolder` → `Companion.destroyNative` for the static release. Both the `close()` path and the Cleaner path are safe. |
| B18 | The Android `/sdcard` auto-import was broken. | [x] | It now reads `getExternalFilesDir(null)` (the per-app external dir). No permission is needed, scoped storage does not affect it, and `adb push` on TV still works. Dropped `READ_EXTERNAL_STORAGE`. |
| B35 | Chinese mode: after the tray changed the mode back, Chinese could not be typed. The Wayland adapter did not receive the cross-client `ModeChanged`. | [x] | Two root causes. **(a) The daemon sent the same change twice:** `set_chinese_mode()` published once on the watch, and the answer batch carried another `ModeChanged`. The same change went out as two `[ModeChanged, None]` batches. The client read the first `None` and stopped, so the second copy stayed in the buffer. The next `send()` was off by one slot = **a permanent protocol desync**. **(b) The adapter polled only the Wayland fd**, so the daemon's proactive push was never read; `chinese_mode` never updated and every key went to the virtual keyboard (English). Fix: the mode is now **shared globally** (`ServerState.chinese_mode: AtomicBool` + `watch::Sender/Receiver`; B20's per-client mode became shared; `switching.rs` is now the pure function `detect_switch`). The daemon's line-read branch records `prev_mode`/`carried_mode`, and after `send_batch` it calls `borrow_and_update()` when the mode changed **and** the batch already carried `ModeChanged` (Deactivate-FW depends on this push, so the code must not eat blindly). The main loop is now `tokio::select!` biased: `mode_rx.changed()` first → push `[ModeChanged, None]` on its own. The adapter gained `reader_fd()`/`read_until_sentinel()`/`drain_pushes()` (a `poll(fd, 0)` gate, whole-batch boundaries). The main loop polls the Wayland fd and the daemon socket fd together; socket POLLIN → drain + apply before the second dispatch. `ImeState::apply_response()` holds the shared response match (`ModeChanged` dedup). The `b20_mode_is_per_client` test became `b20_mode_is_shared` (one IME state, the fcitx/ibus convention). The workspace build and tests pass, and a live test after install works. |
| B36 | Every key's answer arrived one key late. A push batch was taken as the answer, so the protocol stayed off by one slot. This is the formal fix for B35 root cause (b). | [x] | The protocol adds a **reply marker**: `ServerMessage` gained the `Reply` unit variant (`{"type":"reply"}`). Every server→client send is a batch that ends with `{"type":"none"}`. A **reply batch** starts with the `reply` marker, then the payload, then `none`. A **push batch** has no marker: payload, then `none`. The client reads whole batches. On a push it applies the batch and **keeps waiting**. It stops only when it reads a reply (first line = the marker). A push can never be taken as a reply. The daemon's `send_batch(writer, msgs, is_reply)` classifies the 4 call sites (reload/mode push → false; parse-error/reply → true; the payload filters out `None`/`Reply`). Wayland: `read_reply()` (blocks until a reply) + `drain_pushes()` (poll gate). GTK3: `read_and_apply_reply()`. Qt6: `readOneBatch(bool *)` decides `is_reply` from the **first complete line**, not the first chunk, plus the `sendMessage` loop; removed the dead `socketHasData()`. Added 2 wire-format byte-level tests (`tokio::io::duplex`). The workspace build and tests pass; gcc/cmake have no warnings; clippy has no new warnings. |
| B37 | The tray shows the red "?" (disconnected) icon for one frame at boot. | [x] | Two causes. (1) waybar fetches `icon_pixmap` at SNI registration, before the first status poll lands, so the first frame is always the initial `connected: false`. (2) The daemon socket does not exist until `load_slots()` finishes parsing. **Fix 1 (tray):** `main()` runs a bounded pre-registration `query_status()` retry loop (8 × 250 ms) before it registers with the SNI watcher, so the first icon waybar fetches already shows zh/EN. A genuine daemon-down keeps the "?" (the intended warning), and the poll loop recovers later. A `disconnected_state()` helper is shared by the initial state and the poll-failure path. **Fix 3 (daemon):** `ServerState::new_empty()` → `early_bind()` (unix `UnixListener` / windows `TcpListener`) binds the socket the instant the daemon starts → `spawn_blocking(load_slots)` → `install()`. Clients that connect during the brief parse queue on the listener instead of getting `ECONNREFUSED`. `spawn_blocking` is required because `#[tokio::main]` is current-thread. `process_message` gained an empty-bank guard returning a lone `None` (no `slots[cur]` panic, no desync, the reply/none batch invariant holds). `run_server()` now receives the pre-bound listener. `cargo build` + `cargo test --workspace` pass (ime-core 26, hukiime-socket 10, tray 1); the release was built, installed, and `hukiimed`/`hukiime-tray` were restarted; the first boot frame is now correct. |
| B34 | The GTK3 candidate window was still a single-line label (not like the Qt6 B33 / Wayland vertical list). | [x] | `im-hukiime.c` changed the window from one `GtkLabel` to a **vertical list** (a vertical `GtkBox`, one row per candidate: the selkey label + the candidate text). The slot display still follows `space_is_index0` (slot 0 = ␣). `candidate_window_show()` clears and rebuilds each time, clamps to the monitor geometry, and goes below the cursor or flips above on overflow. `set_cursor_location` now calls the shared `candidate_window_position()`. `gcc -Wall -Wextra` is clean, and the workspace build and tests pass. |
| B38 | GTK3: the `composing` flag stayed TRUE after the first commit, so Enter, Del, and ESC were taken from the app. | [x] | `ctx->composing` was updated only in the `preedit` branch of `handle_response`. The `commit` and `reset` branches cleared the preedit but left `composing = TRUE` forever, so the idle-forward gate (`!(chinese_mode && composing)`) never opened again and Enter/Delete/BackSpace/ESC went to the daemon instead of the app. Fix: set `ctx->composing = FALSE` in both the `commit` and `reset` branches (Qt6 and XIM already set it correctly). `gcc -Wall -Wextra` is clean. |
| B39 | Qt6: dead duplicate `else if` branches meant `Config` was never applied and `Reset` never hid the candidate window. | [x] | The `handleResponse` if-chain had `config` twice (the first one was an **empty** body, so the real parser was unreachable) and `reset`/`commit` twice (the `hideCandidates()` copies were unreachable). Effect: the daemon `Config` (selkeys/space_is_index0 after an engine switch or hot reload) was silently ignored, and a Reset left an old candidate window. Fix: removed the empty `config` branch so the real parser is reachable, added `hideCandidates()` to the live `reset` branch, and deleted the dead duplicates. `cmake --build` is clean. |
| B40 | GTK3 + XIM: a raw `write()` to a dead daemon socket raised SIGPIPE and killed the host app or the XIM server when the daemon restarted. | [x] | There was no `MSG_NOSIGNAL` and no SIGPIPE setup anywhere. After a daemon restart, the first write to the old socket killed the whole GTK app (the module lives inside the app process) or the XIM server, so the reconnect logic never ran. Fix: `write()` → `send(..., MSG_NOSIGNAL)` at all 3 sites (GTK3 `send_message` ×2, XIM `ctx_send` ×1). The call returns EPIPE and the reconnect path works. Per-send `MSG_NOSIGNAL` was chosen over process-wide `signal(SIGPIPE, SIG_IGN)` because an IM module must not change the host app's global signal setup. gcc/cmake are clean. |
| B41 | Qt6: `sendMessage` still used raw `::write()` — the same SIGPIPE kill as B40, missed in the B40 sweep. | [x] | `hukiime_input_context.cpp`: `::write` → `::send(..., MSG_NOSIGNAL)` (same as B40; `readOneBatch` uses `::read` and is not affected). `cmake --build` is clean. |
| B42 | Daemon: `ClientState::reload()` panicked (the `slots[current]` index) when the client had connected during the B37 bind-then-load window and `install()` later landed the bank. | [x] | `reload()` built `commit_text` by indexing `self.slots[self.current]`. A client built from an **empty** bank has empty live slots, so the first reload after `install()` panicked and the connection was dropped. That defeated B37's "queue on the listener, get a benign reply". Fix: use `self.slots.get(self.current)` — empty slots simply have no buffer to carry over, then the normal rebuild proceeds. New regression test `reload_from_empty_client_slots_does_not_panic`; hukiime-socket 11/11 pass; clippy shows only pre-existing warnings. |
| B43 | macOS (was "B39" on branch `macos-imkit`; renumbered because master already used B39): two menu-bar icons (one changed picture with the 中/En mode), the Setup window listed no engines, and two engine config formats lived side by side. | [x] | Three causes. **(a)** the leftover `MenuBarController` second `NSStatusItem`; **(b)** `ComponentInputModeDict` in `Info.plist` exposed two TIS modes; **(c)** engines were stored in the legacy `table.cin` + `config.toml`, but Setup and `EngineManager` read only `engines.toml`. Fix: removed `MenuBarController` and the AppDelegate status-item code; the mode is a plain internal `chineseMode` flag (Shift tap / Ctrl+Space / IMK menu); `HukiimeInputController.menu()` override = mode toggle + engine list (`selectIndex`) + "Open Setup…"; `Info.plist` sets `tsInputMethodIconFileKey = dayi3.tiff` + `CFBundleIconFile = dayi3`, no `ComponentInputModeDict`; `Makefile` gained an `icns` target (`icons/dayi3.png` → `iconutil`); config unified on `engines.toml` (`[[engine]]`) for Setup and `EngineManager.load()` (legacy fallback kept). macOS now matches the vChewing/OpenVanilla convention. `make clean && make && make install` green, one TIS source confirmed. See AGENTS.md 8.31. |

### Low priority

| ID | Item | Status | Fix |
|---|---|---|---|
| B19 | The `%selkey` parse did not filter whitespace. | [x] | `rest.chars().filter(!is_whitespace)`. Added 1 unit test. (`%endkey` was removed in B16, so it does not apply.) |
| B20 | There was no per-client state. | [x] | Full per-client (per-connection) state: `ServerState` is now a read-only shared template, and each connection owns a `ClientState` (buffer/candidates/page/mode/engine). `ImeEngine` gained `Sync` + `clone_box()`. `SidecarConfig`/`CinTable`/`TrieNode` gained `Clone`. Removed `Mutex`. Added 2 server.rs unit tests; the workspace passes. Note: B35 later made the mode shared again. |
| B21 | `config_dir()` fell back to `/tmp`. | [x] | `config_dir()`/`tables_dir()` return `anyhow::Result` again and report a clear error when HOME is not set. There is no silent fallback to `/tmp`. |
| B22 | ime-core had no unit tests. | [x] | 47 tests: the B4/B24/B25/B26/B29/B30 regressions + full state-machine coverage (Idle/Composing/Ambiguous/CandidateOpen control keys, space with and without `space_is_index0`, implicit selection `CommitAndCompose`, the NUL sentinel in all 4 states, `clone_box` independence, preedit key-name formatting). Completed 2026-10-08. |
| B23 | Android multi-ABI support and the `loadLibrary` guard. | [x] | Added x86_64 (emulator) and rebuilt arm64-v8a/armeabi-v7a (minSdk 26 → 21, now the same). jniLibs has all 3 ABIs. The `loadLibrary` try/catch delays the failure, and `HukiimeIME` wraps JNI calls in `rustEngineOrNull`. A missing .so no longer crashes `onCreate`. |

---

## 2. Open Items

| ID | Item | Status | Notes |
|---|---|---|---|
| KI-6 | The tray right-click (`NextEngine`) changes only the tray's own engine index. With 2 or more engines, the application that is typing stays on the old engine. | [x] | Fixed 2026-10-14. `NextEngine` changed the per-client `current` index of the connection that sent it. The mode is shared globally (B35); the engine index was not. Fix: the engine index is now **shared globally**. `ServerState` holds `engine_index: AtomicUsize` + `engine_tx: watch::Sender<usize>`. `set_engine_index()` publishes only on a real change. Every connection picks the change up through a third `tokio::select!` branch, and pushes `Commit` (its own leftover buffer) + `EngineChanged` + `Config`. `install()` clamps the shared index when the bank shrinks. 3 new server.rs tests; hukiime-socket 14/14; a live isolated-daemon test passed both directions. See AGENTS.md 8.30. |
| — | xkbcommon integration | [ ] | The Wayland adapter uses a hardcoded US keyboard evdev mapping. |
| — | Chewing (Bopomofo) engine | [ ] | `ChewingEngine: ImeEngine`. |
| — | Windows TSF: preedit + candidate window + VM testing | [ ] | The skeleton is on branch `windows-dev`. |
| — | macOS: merge branch `macos-imkit` back to `master` | [x] | Merged into `master` on 2026-10-14. Only the two docs conflicted; the merge kept the master STE docs and updated them for the merge. `hukiime-macos` builds on Linux (`libhukiime_macos.so`); the workspace build and tests pass. Remaining: review the macOS adapter for the B38–B42 class of fixes. |
| — | iOS keyboard extension | [ ] | Not started. |

---

## 3. Work Log

Newest first. Each entry states what the code does now.

### 2026-10-21 — merge: the unpushed B43 macOS UX commit (was B39 on the branch)

- [x] The 2026-09-06 macOS UX commit (one static icon + IMK menu + `engines.toml` unification)
      was on `macos-imkit` but was never pushed, so the 2026-10-14 merge did not include it.
      `macos-imkit` was pushed and merged into `master` again. Only `AGENTS.md` and
      `docs/STATUS.md` conflicted; all code merged cleanly.
  - The docs renamed the fix **B43** (the branch had called it B39, which collides with
    master's B39 Qt6 fix; the branch's B37 macOS-port id was also dropped — it is covered by
    8.29 in `AGENTS.md`).
  - **Next:** rebuild and live-test the macOS app on this Mac (`make -C macos bundle`),
    confirm the single static icon, the IMK menu (mode + engine list + Setup), and that the
    KI-6 shared daemon index is unaffected (macOS uses the in-process FFI, not the daemon).

### 2026-10-14 — merge: `macos-imkit` into `master`

- [x] Branch `macos-imkit` merged into `master`. The merge adds `crates/hukiime-macos/` (the Rust
      FFI bridge, 13 C exports, cdylib) and `macos/` (7 Swift files, about 840 lines, IMKit). The
      macOS code now shares one tree with the XIM adapter, B37, B38–B42, the SIGTERM fix, and KI-6.
  - Only `AGENTS.md` and `docs/STATUS.md` conflicted. The merge kept the master STE docs and
    updated them for the merge. All code merged cleanly.
  - The header path in the docs was corrected: the header is `crates/hukiime-macos/hukiime_macos.h`
    (not `include/hukiime_macos.h`).
  - **Test:** `cargo build --workspace` passes and builds `libhukiime_macos.so` on Linux.
    `cargo test --workspace` passes (ime-core 47, hukiime-socket 14, cli 9, sidecar 2+2, tray 1).
  - **Next:** review the macOS adapter for the B38–B42 class of fixes (stale composing flag,
    config re-sync after a reload). The macOS path has no socket, so the B40/B41 SIGPIPE class
    does not apply.

### 2026-10-14 — KI-6: the shared engine index

- [x] **KI-6**: With 2 or more engines, a tray right-click (`NextEngine`) changed only the tray's
      own engine index. The application that was typing stayed on the old engine.
  - **Cause:** The engine index was per-client (B20). The zh/en mode is shared (B35), but the
        engine index was not.
  - **Fix:** The engine index is now **shared globally**. `ServerState` gained `engine_index:
        AtomicUsize` + `engine_tx: watch::Sender<usize>`. `set_engine_index()` publishes only on a
        real change (the B10 no-op rule). `handle_client` gained a third `tokio::select!` branch
        (`engine_rx`). It pushes `Commit` (the client's own leftover buffer) + `EngineChanged` +
        `Config` — the same shape as the hot-reload push. `ClientState.current` is a mirror. It
        syncs at connect, on `reload()`, and on the watch push. `install()` clamps the shared index
        when the bank shrinks. The B35 sender-side double-send guard now covers the engine watch
        too (`carried_engine`). The adapters need no change.
  - **Test:** 3 new server.rs tests. hukiime-socket 14/14. A live isolated-daemon test (2 engines,
        2 connections) passed both directions, the no-op case, and the last-engine → EN reset. See
        AGENTS.md 8.30.
  - Files: `crates/hukiime-socket/src/server.rs`.

### 2026-10-14 — documentation

- [x] `AGENTS.md` and `docs/STATUS.md` were rewritten in ASD-STE100 (Simplified Technical English).
      No fact was removed. Long descriptions were split into short sentences.
- [x] macOS facts were added from branch `macos-imkit` (read from source, not from notes):
      `crates/hukiime-macos/` (a Rust cdylib, 13 C exports in `include/hukiime_macos.h`) and
      `macos/Sources/` (7 Swift files, about 840 lines, IMKit). The adapter has no daemon, no
      socket, and no batch protocol. It uses the system `IMKCandidates` fed only the current page,
      PgUp 116 / PgDn 121, Shift tap through `flagsChanged`, Ctrl+Shift engine cycling, an
      `NSStatusItem`, and `~/Library/Application Support/Hukiime/engines.toml`.
- [x] Corrected stale counts: the Android JNI bridge has **11** static natives (not 9). The
      Long-Term item "macOS IMKit adapter" is now done on branch `macos-imkit`.
- [x] Added Open Item KI-6 (the tray `NextEngine` per-client fault, see section 2).

### 2026-10-08 — B22 completed

- [x] **B22**: ime-core unit tests went from 26 to 47. The gaps in state-machine coverage are
      closed: Idle control keys (ESC/BS/non-root), ESC in Composing/CandidateOpen, backspace down to
      an empty buffer, backspace in CandidateOpen (it re-evaluates the previous word), space in
      Composing with no candidates, Ambiguous space with `space_is_index0 = false` (open window /
      single auto-commit / selkeys without the +1 shift), a CandidateOpen out-of-range selkey, root
      and mode-key implicit selection (`CommitAndCompose`), the non-root case where the key is taken,
      the space case with no `space_is_index0`, the NUL sentinel in Ambiguous/CandidateOpen,
      `clone_box` independence from Idle, `preedit()` key-name formatting, and the `selkeys()` /
      `space_is_index0()` accessors. `cargo test --workspace` passes, and ime-core clippy is clean
      (the pre-existing `collapsible_if` in `handle_candidate_open` was collapsed).
- [x] **Qt6 diagnostics removed** (B32 note): the 5 `[hukiime] shift …` / destructor `qDebug` lines
      were removed from the production path (`hukiime_input_context.cpp` + the now-unused
      `#include <QDebug>`). `cmake --build` is clean.

### 2026-10-06 — KI#2: the restart key flood

- [x] While `hukiime-wayland` holds the `zwp_input_method_keyboard_grab_v2`, physical key events go
      to the IM, not to the focused window. If the process died while keys were still held, the
      compositor released the grab and replayed the held presses/repeats straight into the terminal
      (a flood of characters). Fix: **graceful shutdown**. SIGTERM/SIGINT now reach an
      async-signal-safe handler that writes one byte to a self-pipe. The main loop (which polls the
      pipe fd with the Wayland fd and the daemon socket) starts a grace period of at most 3 s.
      During it, the grab stays active and events are processed normally. The loop stops only when
      `keys_down` (the physically held keys) is empty, or when the deadline is reached. With no keys
      held, the exit is immediate. On exit the grab is released on purpose (`release` is the grab's
      destructor) and a final `roundtrip` makes sure the compositor restored normal key routing
      before the process exits. `pkg/systemd/hukiime-wayland.service` dropped
      `ExecStopPost=/bin/sleep 0.5` (the in-process wait replaces it). SIGKILL or a crash can still
      replay (unavoidable — the grab dies with the process). `cargo build` + `cargo test --workspace`
      pass; deployed and the service was restarted.
  - Files: `crates/hukiime-wayland/src/lib.rs` (self-pipe + handler + the main-loop shutdown path);
    `pkg/systemd/hukiime-wayland.service`; docs: this entry + AGENTS.md Known Issue #2 + the
    service-file note.

### 2026-09-20 — XIM: im-config, systemd, and Wine

- [x] **im-config + systemd install**: `im-hukiime-xim` → `/usr/local/bin/`;
      `25_hukiime-xim.{conf,x11_env,x11_launch}` → `/usr/share/im-config/data/`;
      `hukiime-xim.service` → `~/.config/systemd/user/` and enabled (it starts at login and sets
      `DISPLAY=:1`). Note: `im-config -l/-n` refuses to run inside a Wayland session by design, so
      the `XMODIFIERS` routing on this host comes from the Hyprland `env.lua`. A name mismatch was
      found and fixed there: it said `@im=hukiime`, but the server registers as `hukiime-xim`
      (im-hukiime-xim.c:795). It now says `@im=hukiime-xim`.
- [x] **Wine live test**: `wine notepad.exe` (XWayland `:1`) with `XMODIFIERS=@im=hukiime-xim` types
      Chinese through the XIM server. Keys were injected with `xdotool key`. This confirms the full
      Wine path (XIM + daemon + the Dayi table) end to end.

### 2026-09-16 — XIM: candidate window and paging

- [x] **Candidate window**: `show_candidates` changed from a log-only line to a **self-drawn XIM
      popup** (cairo, a separate `g_xdisp` Xlib connection, an `override_redirect` window anchored at
      the X pointer with `XQueryPointer`). The IM side draws the list from the daemon's
      `show_candidates` page slice. The client (imdkit) never receives a candidates callback, so
      selection stays on the physical selkeys. E2E (`test_xim_client.c` `candidates_scenario()`):
      `=` → preedit, `a` → the `[ａ Ａ]` window maps at the pointer as `60x56`, **Space selects slot 0
      → the daemon commits `COMMIT utf8[efbc81]` = `ａ` U+FF41**. `xwininfo -root -tree` confirms the
      60x56 override-redirect window. Screenshot capture was blocked on `:1` by `X_GetImage` (both
      `import` and `xwd` fail with `BadMatch`), so the committed character was verified from the
      server log's pre-CT UTF-8 hexdump.
- [x] **CT-through commit note**: imdkit's client handler `_xcb_xim_handle_commit` passes the **wire
      bytes straight into the callback without transcoding** (clientprotocolhandler.c:538). Against
      COMPOUND_TEXT, the client-side `committed_string` is CT-escaped (for example `ａ` →
      `1b 25 47 ef bd 81 1b 25 40`), not raw UTF-8. Tests therefore check the *routing* (R_COMMIT,
      not forward) on the client, and check the exact character on the server log's hexdump.
- [x] **PgUp/PgDn paging**: `route_press` sends `{"type":"page_up"}` / `{"type":"page_down"}` for XK
      112/117 (im-hukiime-xim.c:597). E2E (`paging_scenario()`): `x` (11 candidates) → page 0
      `n=10 first='水'`, **PgDn → page 1 `n=1 first='㐅'`**, **PgUp → page 0 `n=10`** (all on the
      server log). The adapter consumes the paging keys (the client sees `R_NONE`, not a forward).
      The window height follows the page size.

### 2026-09-12 / 2026-09-13 — XIM server adapter

- [x] **XIM server support** (X11 apps such as Wine, XWayland, GTK3, Qt4) — a new parallel adapter
      `crates/xim-immodule/`. The daemon, ime-core, and the existing adapters did not change.
  - [x] M1 proof of concept: XIM registration, input-context lifecycle, event dispatch, the commit
        of "hi", pass-through — verified end to end.
  - [x] `im-hukiime-xim.c` v2 (590 lines): routing matches the GTK3 `filter_keypress`; the B36 socket
        protocol (the reply marker + the push/None sentinel); the Shift-tap NUL sentinel; Ctrl+Space
        switching; Ctrl/Alt combos pass through. `gcc -Wall -Wextra` is clean.
  - [x] The imdkit sync protocol is fully confirmed: the client side answers every `SYNCHRONOUS`
        message with `sync_reply` (three auto-ack sites in `clientprotocolhandler.c`). The server
        side uses `use_sync_mode = true` / `use_sync_event = false`. `client->sync` is set only
        during an IM→client pass-through forward (imdkit.c:846) and is cleared by
        `_xcb_im_handle_sync_reply` (protocolhandler.c:828). Pumping X events is enough; there is no
        deadlock.
  - [x] `test_xim_client.c`: a programmatic E2E client (no xdotool, no GUI), 5 scenarios (S1 Ctrl+C →
        forward, S2 Shift tap → press forward + release NUL, S3 `h` → commit/preedit, S4 Ctrl+Space →
        consumed + mode change, S5 `h` → the complementary path). It uses the `imdkit` client library
        + `xcb_create_nested_list` to build the input context and set IC focus. It pumps
        `xcb_poll_for_event` + `xcb_xim_filter_event` so the auto-ack flows back.
  - [x] The Makefile gained the `test_xim_client` and `all` targets (`make` builds both binaries).
  - [x] E2E live test: S3/S5 give one commit and one preedit; both paths work. The two gotchas (the
        `create_ic` retry loop + the non-NULL callback) are resolved.
  - [x] **CJK mojibake fix**: an XIM commit is a byte-level protocol, and `xcb_im_commit_string`
        (imdkit) does not transcode. X11 clients (xterm, Wine) default to COMPOUND_TEXT, so raw
        UTF-8 was decoded as single-byte characters and all CJK was wrong. Fix: the adapter
        advertises `{UTF8_STRING, COMPOUND_TEXT}`, records the client's chosen encoding from
        `XCB_XIM_ENCODING_NEGOTIATION` in `xim_cb` (`g_chosen_im_enc`), and `wire_encode()` converts
        each commit/preedit before sending, per the negotiated result (UTF-8 goes as-is; CT goes
        through `xcb_utf8_to_compound_text`; an XLC failure falls back to raw UTF-8 to keep ASCII
        safe). `main()` adds `xcb_compound_text_init()`. imdkit's built-in tables (`lcUniConv/*.h`)
        do not depend on `/usr/lib/X11/locale`; XLC is only escape rules and does not depend on the
        charset. Consistency: GTK3/Qt6/Wayland use Unicode/UTF-8 throughout and have no such bug —
        this is the XIM path only. Verified with xterm: CJK is correct.
  - [x] **Editing keys (BS/Space/Del/Tab) routing investigation** (2026-09-12): the report said
        "after typing Chinese, BS/Space/Del/Tab delete characters". The server log
        (`/tmp/ramdisk/xim-server.log`) confirms: typing (se8 → 黃, s 8 ; 8 → 頌 …) all commits
        correctly; the editing segment BS×3/Del/←/Space×8/Tab×2 all hit the `route_press` gate
        im-hukiime-xim.c:438 `!(chinese_mode && composing)` → **`forward()` back to the app** (after
        a commit, `composing = false`), and the daemon gets no RESET/COMMIT/PREEDIT follow-up.
        **Verdict: not a bug** — after a commit these keys belong to the app's normal editing (BS
        deletes back, Space inserts a space, Del deletes forward, Tab inserts a tab), and hukiime
        does not intervene. The user's expectation was clarified (below).
    - [x] **Next-day conclusion** (2026-09-13): the user confirmed "the app editing normally is
          enough" — forwarding back to the app is correct, and no whole-character
          backspace-recompose is needed. The earlier "not a bug" verdict is final.
    - [x] **Editing-key idle-forward E2E verification** (2026-09-13): `test_xim_client.c` added
          `editing_key_scenarios()`. It sends ESC first (the daemon's `engine.reset()` → `Reset`
          clears composing), then checks BS 22 / Space 65 / Del 119 / Tab 23. Each key asserts
          press + release = 1 forward each = 2 total. All 4 keys pass with 2 forwards. Gotcha: the
          BS press once measured "only 1" right after S5 (which leaves composing = `h`) — that is a
          **test-ordering** effect, not an adapter bug (with composing = true, BS goes to the daemon
          by design to clear composing). `setvbuf(stdout, _IOLBF)` was added because fully-buffered
          stdout made stderr appear before stdout and mixed up the output order.
  - Technical plan: `docs/xim-impl-plan.md` (the M1 function mapping + risks R1–R10). Decisions:
    follow the fcitx5 5.1.21 `src/frontend/xim/` blueprint; **do not** use gcin's private wire; the
    XIM side drops solo-Shift (the push model cannot receive the release event); only Ctrl+Space
    switching is supported.

### 2026-09-02 — B35 and B34

- [x] **B35** Chinese mode: after the tray change, Chinese could not be typed. (a) The daemon sent
      `ModeChanged` twice for the same change (the watch push + the answer), which moved the client
      protocol by one slot. (b) The Wayland adapter's main-loop `poll` watched only the Wayland fd,
      so the daemon's proactive cross-client mode push was never read. Fix: **the zh/en mode became
      shared globally** (`ServerState.chinese_mode` + a `watch` channel; `SwitchingManager` became
      the pure function `detect_switch`). The daemon's `tokio::select! { biased }` lets the client
      task receive another client's mode push, and when "this answer already carried ModeChanged and
      the mode really changed" it calls `borrow_and_update()` to remove the double-send. The adapter
      gained `drain_pushes()` (non-blocking, whole-batch boundary) and now polls the Wayland fd and
      the daemon socket fd at the same time; drained pushes go through `apply_response()` before the
      second dispatch. The receiving side dedups `ModeChanged` (`chinese != self.chinese_mode`) and
      does not set `pending_popup` twice. The `b20_mode_is_per_client` test became
      `b20_mode_is_shared` (one IME state, the same rule the tray follows). The workspace build and
      tests pass, and the live test after install passed (the tray changes the mode → the typing side
      switches back to Chinese at once, with no desync).
- [x] **B34** The GTK3 candidate window changed from a single-line label to a **vertical candidate
      list** (one row per candidate: the selkey label + the candidate text; the first slot is ␣ when
      `space_is_index0` is true). This matches Qt6 B33 / Wayland. `candidate_window_show()` clears
      and rebuilds each time and keeps the cursor positioning and the monitor clamp.
      `set_cursor_location` now calls the shared `candidate_window_position()` and removes duplicated
      positioning code. `gcc -Wall -Wextra` is clean, and cargo build + test pass.

### 2026-09-01 — B28, B29, B30, B31, B32, B33

- [x] **B28** `hukiimed` hot reload: `ServerState` can swap the engine bank (`install`/`snapshot`/
      version), and `ClientState::reload()` re-syncs itself by version (it keeps this client's zh/en
      mode and engine index and commits the leftover buffer first). The server pushes
      `commit`/`engine_changed`/`config` on its own, with no disconnect. `hukiimed.rs` adds
      `watch_config` (1 s polling, mtime + length, no new dependency); a failed reload keeps the old
      bank. `socket_path()` gained the `HUKIIME_SOCKET` override. 3 new server.rs unit tests; the
      workspace build and tests pass; the isolated-daemon live test passed.
- [x] **B29** Chinese mode, Ambiguous state: `=` + a letter/digit/symbol lost the `=X` extension (the
      `=` was lost). `handle_ambiguous` gained the mode-key implicit-selection branch (the same rule
      as `handle_candidate_open`). Android (the shared JNI engine) and the daemon are both fixed; 1
      new ime-core unit test; ime-core 25/25; the workspace build and tests pass.
- [x] **B30** `==`/`===` showed only 區 instead of the real candidates: the B29 guard gained
      `&& !can_extend(key)`. When the mode key is a valid extension, the code does not select and
      takes the buffer-push path. Android and the daemon share the engine, so both are fixed; 1 new
      ime-core unit test; ime-core 26/26; the workspace build and tests pass.
- [x] **B31** The Android touch keyboard symbol page: `=` could not extend because the page changed
      the mode to English. `DayiKeyboardView` removed `symAutoSwitchedToEn`; KEY_SYM is now a pure
      toggle and `chinese_mode` does not change.
- [x] **B32** Qt6 physical-keyboard Shift detection: fixed Known Issue #5 (the first Shift after
      focus did not change the mode) and the combo false-trigger (a Shift+A×N release changed the
      mode again). `HukiimeInputContext` added a `QTimer` (350 ms) + `m_tap_pending`/
      `m_sent_after_arm`: arm on press; a non-Shift key press marks a combo and stops the timer; the
      release always clears the pending flag and sends the sentinel only when no combo happened; the
      timer covers a missing release. The C++ build passes and a qterminal live test passes (a lone
      tap changes the mode, a combo does not); the Rust workspace build and tests pass.
- [x] **B33** The Qt6 candidate window: a single-line QLabel fixed at the screen bottom-center became
      a **vertical candidate list with cursor-following position**. `showCandidates(QStringList)`
      draws one row per candidate (the selkey label + the candidate text; the first slot is ␣ when
      `space_is_index0` is true), a `Qt::Popup` with a dark background, light text, and rounded
      corners. `cursorAnchorGlobal()` gets the real text cursor rectangle through
      `QWidget::inputMethodQuery(Qt::ImCursorRectangle)`. The first version used the widget's
      bottom-left, so the candidates always appeared at the start of the line and did not follow the
      cursor; the Wayland path was correct because the compositor uses `set_cursor_rectangle`. After
      the fix, following is verified. With no widget it falls back to below the main screen. The
      window goes below the cursor, flips above on overflow, and clamps to `availableGeometry`.
      `handleResponse` collects the raw candidates and the label logic moved to the view. The C++
      build passes, and a minimal Qt6 line-edit app live test confirms the vertical list and the
      cursor positioning (qterminal uses the same path).

### 2026-08-31 — B20, B26, B27

- [x] **B20** per-client (per-connection) state: `ServerState` became a read-only shared template,
      and each socket connection owns a `ClientState` (buffer/candidates/page/mode/engine).
      `ImeEngine` gained `Sync` + `clone_box()`, and `SidecarConfig`/`CinTable`/`TrieNode` gained
      `Clone`. The server removed `Mutex` (one task, one client). 2 server.rs unit tests (buffer
      independence across clients + mode independence across clients); the workspace build and tests
      pass. Note: B35 later made the mode shared again.
- [x] **B26** Android `=-` (physical keyboard) broken + **B27** at page > 0 a selkey/root key was
      taken for a candidate commit. Same root cause and fix: `handleKey` first checks
      `eng.canExtend(key)` before the selkey intercept, so extendable keys go back to the engine.
      Added `ImeEngine::can_extend()` + the JNI `canExtend` + `RustEngine.canExtend` + 2 ime-core
      unit tests; ime-core 24/24; the workspace build and tests pass. The touch path is fixed the
      same way.

### 2026-08-30 — B24, B25, B17, B23, B18, B14

- [x] **B24** In extend mode (a buffer that starts with `=`) a selkey could not select a candidate
      and cleared the buffer (`=1`/`=2`/`=3`/`=8` …). ime-core removed the `in_extend_mode()`
      condition and the dead code; an out-of-range selkey is now taken with the buffer kept. Live
      test + 2 unit tests.
- [x] **B25** `=--` was not typable (the Ambiguous selkey chose "select" before "extend" → it now
      extends first, the same rule as B4). Live derivation + 2 unit tests.
- [x] **B17** Android JNI double release (Rust `FREED` idempotent + Kotlin Cleaner/Closeable; the
      JNI symbol binding was live-tested).
- [x] **B23** multi-ABI (x86_64 added, 3-ABI jniLibs) + the `loadLibrary` guard + `rustEngineOrNull`
      crash safety.
- [x] **B18** the Android auto-import now reads `getExternalFilesDir(null)` (TV `adb push` still
      works; `READ_EXTERNAL_STORAGE` dropped).
- [x] **B14** `hukiime-ctl` duplicate `add` / leftover files from `remove` (live test: a duplicate
      add is blocked, and `remove` does not touch the external .cin).

### 2026-08-28 — first review pass

- [x] A full code review (11 crates + the Android Kotlin app, three parallel batches).
- [x] Each bug above was verified (not guessed).
- [x] `CLAUDE.md` → `AGENTS.md` (`CLAUDE.md` became a symlink).
- [x] This file was created.
- [x] The B7–B10 fixes (removed `ToggleKey::Alt`, the `'\x00'` sentinel, the English-mode control
      character, and the `SetChineseMode` same-value repeat), with added unit tests.
