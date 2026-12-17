# Windows TSF IME — Install and Test Guide

This guide installs the `win_tsf.dll` text service on a Windows 10/11 machine
(a VM is fine) and verifies Dayi 3-key input end to end.

Phase 1 scope: one engine (the first `[[engine]]` entry), mode per app,
candidate window anchored at the mouse pointer. No installer yet — install
is manual by design.

## 1. Get the DLL

Option A — CI artifact (recommended, no toolchain needed on the VM):

1. Open the repo on GitHub → Actions → the latest `windows-dev` CI run.
2. Download the artifact **`win_tsf-dlls`**. It contains two files with the
   same name in different folders:
   - `target/x86_64-pc-windows-msvc/release/win_tsf.dll` — 64-bit
     (Notepad, Office x64, browsers).
   - `target/i686-pc-windows-msvc/release/win_tsf.dll` — 32-bit
     (older Office, some games). You can skip it for a first test.

CI builds use `-C target-feature=+crt-static`, so the DLL needs no separate
VC runtime.

Option B — build on the VM:

1. Install Rust (`rustup`) and Visual Studio Build Tools (C++ workload).
2. In a checkout of this repo:
   ```powershell
   cargo build -p win-tsf --target x86_64-pc-windows-msvc --release
   ```
   The DLL is `target\x86_64-pc-windows-msvc\release\win_tsf.dll`.

## 2. Place the files

Keep the file name **`win_tsf.dll`** for both bitnesses — the DLL finds its
own path during registration by searching the process module list for that
exact name (`get_dll_path()` in `registration.rs`). Never rename it. Put
each bitness in its own folder:

```
C:\Program Files\hukiime\x64\win_tsf.dll     (64-bit)
C:\Program Files\hukiime\x86\win_tsf.dll     (32-bit, optional)
```

For a first test, only the x64 copy is needed.

The input table (not bundled — licensing): copy these from the repo:

```
crates\cin-parser\tests\data\dayi3.cin   ->  %APPDATA%\hukiime\tables\dayi3.cin
crates\sidecar\tests\data\dayi3.toml     ->  %APPDATA%\hukiime\tables\dayi3.toml
```

(`%APPDATA%` = `C:\Users\<you>\AppData\Roaming`.)

## 3. Write engines.toml

Create `%APPDATA%\hukiime\engines.toml`:

```toml
[[engine]]
cin = '%APPDATA%\hukiime\tables\dayi3.cin'
toml = '%APPDATA%\hukiime\tables\dayi3.toml'
icon = 'dayi3'
```

Use single-quoted TOML strings so the backslashes need no escaping.
`%APPDATA%` and other `%VAR%` tokens (`%USERPROFILE%`, `%LOCALAPPDATA%`) are
expanded by the IME at load time, so the sample above works for any user
without editing. Paths must be absolute. `toml` and `icon` are optional.

## 4. Register the COM server

Open an **elevated** PowerShell (Run as administrator):

```powershell
regsvr32 "C:\Program Files\hukiime\x64\win_tsf.dll"
```

Expected: the "DllRegisterServer in ... succeeded" dialog. This writes
`HKCR\CLSID\{3E7E6A5F-...}\InProcServer32` and registers the TSF language
profile for zh-TW (LCID 0x0404).

Verify:

```powershell
reg query "HKCR\CLSID\{3E7E6A5F-C8B2-4D3A-9F01-A2B345678901}\InProcServer32" /s
```

## 5. Add the IME in Settings

1. Settings → Time & language → Language & region.
2. Make sure **Chinese (Traditional)** is in the preferred-language list
   (Add a language if not).
3. Click the `...` next to it → **Language options** → under Keyboards,
   **Add a keyboard** → pick **hukiime**.
4. Switch input methods with **Win + Space**. hukiime shows in the input
   indicator list.

If it is not in the list: sign out and back in (ctfmon caches the profile
list), and check the log (step 6).

## 6. Test in Notepad

The debug log is `C:\Users\Public\hukiime-tsf.log`. Watch it:

```powershell
Get-Content C:\Users\Public\hukiime-tsf.log -Wait
```

Expected lines: `ActivateEx`, `key sink advised`, `engine loaded: ...`.

Default mode is English. Toggles: a lone **Shift tap**, or **Ctrl+Space**.

In Chinese mode (Dayi 3-key):

| Keys | Expected |
|---|---|
| `a` | preedit `人` appears inline (underlined composition) |
| `Space` | commits the first candidate |
| `'` `[` `]` `-` | select candidate 1..9 |
| `=a` | full-width `ａ`, Space commits |
| `x` then `PgDn`/`PgUp` | candidate paging (11+ results) |
| `Esc` | clear the buffer |
| letter then `Shift+letter` | commits the shifted letter (Shift+printable literal rule) |

Notes: the candidate window follows the **mouse pointer** in phase 1, not
the caret. Mode is per app for now (each app starts from the sidecar
`default_chinese`).

## 7. 32-bit apps (optional)

64-bit processes load the x64 DLL; 32-bit processes load the i686 one.
Register the i686 copy with the **32-bit** regsvr32 (it writes the WOW64
registry view, which is what 32-bit processes read):

```powershell
%WINDIR%\SysWOW64\regsvr32.exe "C:\Program Files\hukiime\x86\win_tsf.dll"
```

Both files must keep the name `win_tsf.dll`, in separate folders (see
step 2). One name for both bitnesses in one folder is fine for the
registry — each regsvr32 writes its own view — but the self-lookup inside
the DLL matches by file name, so never rename the file.

## 8. Uninstall

Elevated PowerShell:

```powershell
regsvr32 /u "C:\Program Files\hukiime\x64\win_tsf.dll"
%WINDIR%\SysWOW64\regsvr32.exe /u "C:\Program Files\hukiime\x86\win_tsf.dll"   # if installed
```

This removes the CLSID tree and unregisters the TSF profile. Then delete
the folders.

## 9. Troubleshooting

| Symptom | Check |
|---|---|
| regsvr32 error 0x8007007E | wrong DLL bitness for that regsvr32; or an old DLL needing vcruntime (use the CI crt-static build) |
| regsvr32 error 0x80040201 / DllRegisterServer failed | check the log; usually a registry permission problem — use an elevated prompt |
| IME not in the keyboard list | sign out/in; confirm `reg query` shows InProcServer32; check the log for `ActivateEx` |
| `engine load failed` in log | engines.toml path wrong or dayi3.cin missing — the log prints the failing path |
| nothing happens in the app | confirm the input indicator shows hukiime (Win+Space); look for `DllGetClassObject` / `ActivateEx` lines in the log |
| preedit never appears | the app may not support TSF composition (rare in modern apps); try Notepad/Word first |
