# Windows TSF Adapter Technical Plan (hukiime-windows)

> Goal: make the Windows TSF adapter (`crates/win-tsf`) work. This plan replaces the
> daemon + TCP design on the `windows-dev` branch with the **bypass** design (engine
> inside the DLL), the same pattern Android and macOS already use.
>
> **Primary reference**: the official Microsoft IME sample,
> `microsoft/Windows-classic-samples` → `Samples/IME` (MIT, C++). It is the canonical
> end-to-end TSF IME: DLL exports, text service, key event sink, edit sessions,
> composition, candidate window, `ITfCandidateListUIElement`, registration. Every
> shell file we plan maps 1:1 to a sample file. TSF docs on learn.microsoft.com +
> this sample + windows-rs bindings are enough to write the whole shell.
>
> **Secondary reference**: `keithligh/KeyKeyWin` (MIT, 2026) — a Rust-engine + C++ TSF
> shell IME whose shell is a reorganization of the same MS sample. We keep it only for
> its field-recorded pitfalls (section 8), not as the file map.
>
> Status: plan only, not started. Based on the `windows-dev` skeleton
> (`win-tsf` ≈ 1,100 lines: lib 132, text_service 450, socket 228, registration 160,
> candidate_window 166, class_factory 61).
>
> Last updated: 2026-12-16

## 1. Architecture

```
Windows app (x64 or x86)
   │  TSF loads the IME in-process (one COM server instance per app)
   ▼
win_tsf.dll   ← one DLL holds everything: no daemon, no socket, no FFI
   ├── TSF COM shell (windows-rs)
   │     ITfTextInputProcessor / ITfKeyEventSink / ITfComposition /
   │     ITfCandidateListUIElement / ITfLangBarItemButton
   ├── adapter logic (key routing, paging, mode) = the Windows twin of GTK3/Qt6/XIM
   └── ime-core::TableEngine  (direct cargo dependency, same process)
         └── cin-parser (.cin) + sidecar (.toml)
```

**No bridge crate is needed.** macOS needs the C ABI because its shell is Swift.
Android needs JNI because its shell is Kotlin. The Windows shell is already Rust
(`win-tsf`), so the engine is a plain cargo dependency. There is no FFI boundary at
all. The only interface is COM (forced by TSF), and windows-rs handles it.

**Key decision — why bypass, not daemon + TCP (the current `socket.rs`):**
a TSF DLL is an in-process COM server loaded into every host app. When the host is a
UWP/AppContainer process or a sandboxed process (browsers), a connection to
localhost TCP or a named pipe can be blocked. KeyKeyWin records the same fault for
the old KeyKey `BaseIMEServer.exe`: "broken by AppContainer/UIPI". So the TCP
loopback path (port 51423) is retired on Windows. The bypass pattern also matches
the existing Android (8.15 hot reload) and macOS (8.29) designs.

**Not doing** (deliberately scoped out, all of them are KeyKeyWin product features):
- No Cantonese Viterbi, no `KKLM2026` mmap lexicon, no sqlite user-phrase learning.
- No Direct2D/DirectWrite UI (GDI is enough at first; the GTK3/XIM candidate
  windows are cairo/GDI-class too).
- No installer/updater (a PowerShell install script is enough for now).
- No tray/daemon: the mode indicator is the TSF language-bar button (phase 2).

## 2. Programming languages

| Language | Use |
|---|---|
| **Rust** | Everything: TSF COM shell + engine + registration. Reuses `ime-core`, `cin-parser`, `sidecar` unchanged |
| No C++ / no C ABI / no Swift/Kotlin | KeyKeyWin's C++ shell is its own choice; the existing skeleton proves windows-rs works |
| PowerShell | install/uninstall script (dual-arch regsvr32 + file copy), like KeyKeyWin's portable ZIP |
| YAML | GitHub Actions Windows CI |

## 3. Libraries / crates

**Dependencies:**

| crate | version | purpose |
|---|---|---|
| `windows` + `windows-core` | 0.61 (already) | TSF/COM/Win32 bindings. Keep current features: `Win32_UI_TextServices`, `Win32_System_Com`, `Win32_System_Registry`, `Win32_System_LibraryLoader`, `Win32_UI_Input_KeyboardAndMouse`, `Win32_UI_WindowsAndMessaging`, `Win32_Graphics_Gdi` |
| `ime-core` / `cin-parser` / `sidecar` | workspace | engine + table parsing, direct dependency |

**Removed when the socket retires:**

- `hukiime-socket`: not in the dependency tree (bypass).
- `serde` / `serde_json`: only existed for the socket JSON protocol; remove with `socket.rs`.
- `crates/win-tsf/src/socket.rs`: delete the whole file.

**Not added:** no Direct2D, no sqlite, no updater dependency, no C ABI header.
Do not use `eprintln!` for logging: the DLL loads inside every app and has no
stdout. Start with no logging, or a debug-only file log under `%LOCALAPPDATA%`.

`win-tsf` stays a workspace member with `#![cfg(windows)]` (it compiles as an empty
library on Linux, as today).

## 4. File layout of `crates/win-tsf`

| File | State | Official MS IME sample counterpart (`Samples/IME/cpp/SampleIME`, MIT) |
|---|---|---|
| `lib.rs` (DLL exports + GUIDs) | exists, 132 lines | `DllMain.cpp` |
| `class_factory.rs` | exists, 61 lines | `Server.cpp` (ClassObject) |
| `text_service.rs` (ITfTextInputProcessor + ITfKeyEventSink + routing) | exists, 450 lines | `SampleIME.cpp` (the TextService class) + `KeyEventSink.cpp` |
| `registration.rs` | exists, 160 lines (DllRegisterServer crash still open) | `Register.cpp` + `TfInputProcessorProfile.cpp` + `RegKey.cpp` ← diff against these while debugging |
| `candidate_window.rs` | skeleton, 166 lines | `CandidateWindow.cpp` + `TipCandidateList.cpp` |
| `edit_session.rs` | **new**: `ITfEditSession` + `ITfComposition` preedit | `EditSession.cpp` + `StartComposition.cpp` / `EndComposition.cpp` / `Composition.cpp` |
| `ui_element.rs` | **new**: `ITfCandidateListUIElement` (fullscreen / UILess apps) | `CandidateListUIPresenter.cpp` |
| `input_buffer_window.rs` | **new (phase 2)**: preedit fallback window when the host rejects `StartComposition` | none in the sample — KeyKeyWin's `InputBufferWindow.cpp` is the only map |
| `lang_bar.rs` | **new (phase 2)**: `ITfLangBarItemButton` shows 中/EN | `LanguageBar.cpp` + `ButtonWindow.cpp` |
| `socket.rs` | **delete** | — (in-process, like every TSF IME) |
| `win_tsf.def` | **new**: strips the x86 decorated export names | `SampleIME.def` (the sample uses the same trick) |

## 5. Where the daemon concepts map to

| Linux (daemon model) | Windows (bypass model) |
|---|---|
| one socket connection = one `ClientState` (B20) | each app loads its own DLL copy + one `TextService` instance = natural per-app state; buffer/candidates/page hang on it directly |
| `PAGE_SIZE` paging + page offset (server.rs) | implement in the shell (mirror the Android Kotlin version; `sidecar::abs_index()` is already shared — call it) |
| globally shared zh/en mode (B35) + engine index (KI-6) | phase 1: **per-app** (same decision as macOS 8.31: `chineseMode` per `IMKInputController`). For cross-app sync later, add an HKCU registry mirror, read on focus |
| hot reload, file polling (B28) | Android 8.15 pattern: on focus, check mtime → rebuild the engine |
| tray 中/EN icon | language-bar button `LangBarButton` (phase 2) |

## 6. Build, dual architecture, registration

- Targets: `x86_64-pc-windows-msvc` **and** `i686-pc-windows-msvc`. A 32-bit app must
  load a 32-bit DLL — a hard TSF rule. KeyKeyWin ships KeyKeyTSF64.dll +
  KeyKeyTSF32.dll for the same reason.
- Toolchain: MSVC Build Tools (rustc needs its linker). No separate C++ compiler.
- Static CRT: `-C target-feature=+crt-static` removes the VC++ Redistributable
  dependency (supported on the x64 MSVC target since Rust 1.72; verify i686 in CI,
  fall back to the dynamic CRT if it fails).
- Exports: `DllGetClassObject` / `DllCanUnloadNow` / `DllRegisterServer` /
  `DllUnregisterServer`. On x86 the `extern "system"` names are decorated; strip
  them with a `.def` file (pass through `build.rs` with
  `cargo:rustc-link-arg=/DEF:win_tsf.def`).
- Registration: `regsvr32` (the 64-bit host writes the CLSID main key, the 32-bit
  host writes WOW6432Node) → `DllRegisterServer` calls
  `ITfInputProcessorProfileMgr::RegisterProfile`. The DLL must sit in a
  system-trusted directory and registration needs administrator rights. The
  `windows-dev` branch is still debugging a `DllRegisterServer` crash — line-by-line
  comparison with the sample's `Register.cpp` / `TfInputProcessorProfile.cpp` is the
  fastest path (they are the reference every later project copied).

## 7. CI (add now, before more feature work)

One GitHub Actions `windows-latest` job is enough:

1. `rustup target add x86_64-pc-windows-msvc i686-pc-windows-msvc`
   → `cargo build -p win-tsf --target <each> --release`
2. `cargo test -p ime-core -p cin-parser -p sidecar` (these suites must be green on
   Windows anyway).
3. `regsvr32` + `reg query` smoke test. This breaks the current debug loop: every
   push validates registration automatically, no local VM needed.

## 8. Pitfalls recorded by KeyKeyWin (worth keeping in mind)

- **Chromium `TSFTextStore` is sensitive to `ITfRange::SetText`**: paging must only
  move the candidate list, never mutate the composition range.
- **Upgrade hot-swap**: `ITfInputProcessorProfileMgr::ReleaseInputProcessor(...,
  TF_RIP_FLAG_FREEUNUSEDLIBRARIES)` lets open apps pick up a new engine DLL without
  restarting them.
- Dual architecture (x64 + x86) is mandatory, not optional.
- Static CRT keeps the installer free of the VC++ Redistributable.

## 9. Development order

1. Delete `socket.rs`; `text_service.rs` calls `ime-core` directly; add
   `win_tsf.def`; get CI green.
2. `edit_session.rs`: preedit through `ITfComposition` (the open TODO in AGENTS.md).
3. Finish `candidate_window.rs` + `ui_element.rs`.
4. Fix `registration.rs` against the sample `Register.cpp`; write the PowerShell
   install script.
5. Phase 2: `input_buffer_window.rs` (StartComposition-rejection fallback for
   Chromium / some UWP hosts), `lang_bar.rs`, cross-app mode sync.

## 10. Reference sources (tiered)

**Tier 1 — the canonical skeleton: the official Microsoft IME sample (MIT).**
`microsoft/Windows-classic-samples` → `Samples/IME/cpp/SampleIME` (~50 files).
Every TSF IME in the wild — KeyKeyWin included — is a reorganization of this
sample's structure. The section 4 table maps our files to it directly. Reading the
matching learn.microsoft.com "How To" page for each interface
(`ITfTextInputProcessor`, `ITfKeyEventSink`, `ITfComposition`, `ITfEditSession`,
`ITfCandidateListUIElement`, `ITfLangBarItemButton`, profile registration) plus this
sample is enough to write the whole shell from scratch. windows-rs already removes
the worst part (COM vtable plumbing), so most sample files shrink a lot.

**Tier 2 — Rust + TSF IMEs, same stack (checked 2026-12-16):**

| Project | License | What to look at |
|---|---|---|
| `esehehelp/setsuna-ime` | MIT | Japanese IME, Rust, TSF (Windows) + fcitx5. The only permissive Rust TSF shell: safe to borrow code |
| `saschanaz/ime-rs` | none stated | Incremental Rust port of the MS sample; read-only map of "sample file → windows-rs code" |
| `RagibHasin/uo-keyboard` | MPL-2.0 | Small, recent, plain Rust TSF IME (file-level copyleft: read freely, copying keeps that file MPL) |
| `huanfeng/WindInput` | GPL-3.0 | Closest product shape to hukiime: Rust, code-table (Wubi) IME, TSF + macOS + fcitx5, very active |
| `LeafHW/hufu-ime-rust` | GPL-3.0 | Rust engine + Huma code scheme, Windows TSF stable, fcitx5 works |
| `Zosuya/Tsunagi-IME` | GPL-3.0 | Windows TSF, zh/ja auto-detect |
| `0c-biggo/0c-ime` | AGPL-3.0 | windows-rs TSF shell (x64 + i686) — but daemon + named pipe, the pattern we rejected; read-only |
| `lss1314dks/Plume-IME`, `dec32/ajemi` | none stated | read-only |

License rule for our MIT project: copy code only from MIT sources (the MS sample,
setsuna-ime). GPL/AGPL/no-license projects are for design reading only — never paste
their code. This is also why KeyKeyWin (MIT) is safe to borrow from, but we do not
need to: it is itself Tier-1 code.

**Tier 3 — pitfall records.** KeyKeyWin's README/issues (section 8) and the
`0c-ime` windows README (dual-arch + WOW6432Node deployment notes). Knowledge,
not code.
