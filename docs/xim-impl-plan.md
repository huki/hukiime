# XIM Adapter 技術計畫 (M1)

> 目標：新增 `hukiime-xim` adapter，讓 X11/XWayland app（Wine、xterm、GTK3/Qt4 等非 Wayland 環境）能透過標準 XIM protocol 連到 `hukiimed`。
>
> **定位**：第四支並列 adapter（與 GTK3 / Qt6 / Wayland 平級），**零改動** daemon / ime-core / 既有 adapter。
>
> **參考實作**：fcitx5 5.1.21 `src/frontend/xim/`（723 行 + 60 行 header，XCB 直連）。gcin **不**作 server 參考（gcin 是自訂 wire protocol + 隨機 seed，非標準 XIM — 見 `AGENTS.md` 討論紀錄）。
>
> 更新時間：2026-09-12

## 1. 架構

```
X11 app ──XOpenIM()──→ [XIM wire] ──hukiime-xim (adapter, 本計畫)──[Unix socket, B36 reply-marker]──hukiimed
                                                                              ↑
                              (daemon / ime-core / B20 per-client / B28 hot reload / B35 shared mode 全自動生效)
                              (GTK3 / Qt6 / Wayland 三支 adapter 不受影響)
```

Adapter 端職責：
1. XIM server 註冊（`XCreateIMServer` 等價物）向 X server 宣告「我是 @im=hukiime」。
2. 收到 app 的 IC 生命周期事件 → 映射成 `ClientMessage`（`Activate`/`Deactivate`/`Reset`/`KeyEvent`...）送 daemon。
3. 收到 daemon 的 `ServerMessage`（`Commit`/`Preedit`/`ShowCandidates`/`ModeChanged`/`Config`...）→ 用 XIM wire 的 `XIM_COMMIT`/`XIM_PREEDIT_DRAW`/自畫候選視窗 回灌 app。
4. 自己畫候選視窗（X11 視窗 + cairo，借 GTK3 `im-hukiime.c:candidate_window_*` 結構）。

**不做的**（刻意 scope out）：
- 不做「私有 protocol」（gcin 路徑，封閉生態，無必要 — 見上文）。
- 不做 solo-shift mode toggle（push 模型收不到「單鍵 Shift release」，物理上不可能；XIM 端只支援 `Ctrl+Space`）。
- 不做 XCB_XIM_STATUS_AREA（status 視窗）— M2 再說。

## 2. 語言選擇：C（非 Rust FFI）

| 方案 | 優 | 劣 | 結論 |
|---|---|---|---|
| **C + Xlib + IMdkit**（fcitx5/gcin 都用） | XIM server C API 完整、header 標準；Debian 有 `libx11-dev` `libxi-dev` `libxkbcommon-dev`；可直連現有 IMdkit bundle（gcin/Ime 都已 bundle） | 跟 hukiime 主體（Rust）不同語言；要獨立 Makefile | ✅ **選** |
| Rust + `x11rb` FFI | 與主體一致 | `x11rb` 0.14 沒有 XIM server binding（只有 client）；server API 要自己 FFI 包 `libxi18n.so`，且 IMdkit server 端 C 沒有 Rust wrapper | ❌ |
| Rust + `x11` crate FFI 包 Xlib | 語言一致 | 同上 FFI 工作量 + 要管理跨語言 memory（C string、`XIMFilterProc` callback） | ❌（M1 不做） |

理由：XIM wire 的 server 端 API 是 C-only 的 IMdkit bundle（`libxi18n.so` + `XCreateIMServer` 等），C 直接鏈接最省事、可借 gcin/fcitx5 的 header 與 pattern。adapter 本質是薄層（socket 橋接 + X11 視窗），C 體積小、依賴少（`libx11` `libxi` `libxkbcommon` `libcairo` `pcre2` 或不用），且 **與 `im-hukiime.c`（GTK3 adapter）同語言**，可共用候選視窗排版邏輯（X11/Cairo 通用）。

**Cargo 工作區不含此 crate**（跟 GTK3/Qt6 adapter 同樣獨立 build：`make` / `cmake`）。

## 3. 檔案結構

```
crates/xim-immodule/                    # 與 gtk-immodule/ qt-immodule/ 平級
├── Makefile                            # cc -shared -o libhukiime-xim.so *.c `pkg-config --cflags --libs x11 xi xkbcommon cairo`
├── im-hukiime-xim.c                    # 主檔：XIM server + IC + callback + socket 橋接 + 候選視窗
├── hukiime-xim.h                       # 共用 typedef / 常數
├── xim-server.c                        # (選) XCreateIMServer + XIMFilterProc 實作
├── xim-ic.c                            # (選) InputContext 生命周期 + forward/commit/preedit
├── xim-candidate.c                     # (選) 自畫候選視窗（X11 + cairo）
└── hukiime-xim.imconfig                # im-config 資料檔（讓 `im-config -m` 認得）
```

> 單一 `im-hukiime-xim.c`（~800-1200 行）也可接受，跟 GTK3 單檔慣例一致；若拆檔，上面 3 個 .c 較合理。建議先單檔起步。

`~/.config/systemd/user/hukiime-xim.service`（新）：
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

`/etc/xdg/hukiime/`（新，im-config 資料）：
- `hukiime-xim.anthology` — im-config registry
- `hukiime-xim.imconfig` — `Index=1; Name=hukiime; Type=xim;`

## 4. Function 對照表（fcitx5 → hukiime-xim）

> 「fcitx5 位置」欄是 `/tmp/opencode/fcitx5-5.1.21/src/frontend/xim/xim.cpp` 的行號，供實作時對照抄結構。

| # | hukiime-xim 要做的事 | fcitx5 對應（`xim.cpp`） | hukiime 可借的既有 code | 備註 |
|---|---|---|---|---|
| 1 | XIM server 註冊：連 X display，`XCreateIMServer(XIMFilterProc)`，宣告 `XNDefaultStyle`（`XIMPreeditPosition` + `XIMStatusArea`）、`XNCoreStyles`（`XIMPreeditCallbacks` + `XIMStatusNothing`）、`XNLocaleName`、`XNFilterMask = KeyPressMask\|KeyReleaseMask`、`XNEncoding = COMPOUND_TEXT\|UTF8_STRING` | `XIMServer` ctor line 136-186（`xcb_im_create`）；`style_array[]` line 61-88 | 無 — 全新 | 宣告 `Position`（OnTheSpot）**+** `Callbacks`（自視窗）兩組 style，讓 app 選 |
| 2 | 收到 IC 建立（`XIM_CB_CREATE_IC`）→ 開 socket 連 `hukiimed` + 送 `Activate` | `XCB_XIM_CREATE_IC` 分支 line 597-605 | `SocketClient::connect()`（`hukiime-wayland/src/lib.rs:100 附近`）；GTK3 `im-hukiime.c` 的 `sock_connect` | 每個 IC 一條 socket 連線（B20 per-client 自動生效）|
| 3 | 收到 IC 斷線（`XIM_CB_DISCONNECT`）→ 送 `Deactivate` + 關 socket | `XCB_XIM_DISCONNECT` line 574-577 | GTK3 `focus_out` 路徑（80ms debounce） | 借 B2 `reset_composition` 已在 daemon 端處理 |
| 4 | 收到 SetICValues（cursor 位置更新）→ **暫不送 daemon**（XIM 沒這個 request），只在內部記錄 spot 供候選視窗定位 | `XCB_XIM_SET_IC_VALUES` line 609-612 | 無 | fcitx5 只 `updateCursorLocation`；hukiime 同樣只更新本地 |
| 5 | **forward key 到 app**：`XmbLookupString` 或 `XSendEvent` 把 keycode+state 包成 `XKeyEvent` 餵回 client | `forwardKeyImpl` line 426-459（`xcb_im_forward_event`） | 無 — 全新 | X11 版：`XSendEvent(client, False, ...)` + `XSync`；借 Wayland `pending_forward` 的 state 概念 |
| 6 | **Preedit 顯示（Position）**：`XmbTextLookupString` 把 preedit string + feedback（underline/caret）送 app 畫進視窗 | `updatePreeditImpl` line 460-543 | `ime-core` 的 `preedit()` method（B 已存在，`TableEngine::format_preedit`） | fcitx5 用 `xcb_im_preedit_draw_callback`；X 標準版用 `XmbTextLookupString` + `XLookupFeedback` 陣列（underline/reverse）|
| 7 | **Preedit 顯示（Callbacks，自視窗）**：XIM 端畫自己的 X 視窗 + cairo 渲染 CJK + 下劃線 + caret | `XIM_CB_PREEDIT_DRAW` 路徑（fcitx5 丟給 UI module） | `im-hukiime.c:candidate_window_*` 的 cairo 排版邏輯（行高/font/基線） | M1 先做 Position；Callbacks 視窗 M2 才做 |
| 8 | **Commit**：`XmbLookupString` 把最終文字送 app | `commitStringImpl` line 405-423（`xcb_im_commit_string`） | daemon 端 `ServerMessage::Commit` 已有 | 借 GTK3 `handle_response` 的 `commit` 分支 |
| 9 | **候選視窗（自畫）**：新 X11 視窗（override-redirect）、cairo 繪製列表（selkey + candidate 字元、依 `space_is_index0` 顯示首槽 ␣ 或 selkey0）、跟隨 cursor 定位、滑鼠 click → 回送 `KeyEvent(selkey)` | fcitx5 **沒有**（丟給 UI module）→ 借 gcin `xcim-client` 或 fcitx5 `modules/xim-ui` 的候選視窗 | `im-hukiime.c:candidate_window_add_row` + `candidate_window_position` + `candidate_window_show`（B34 的直向列表）；`hukiime-wayland/src/lib.rs:233 CandidateWindow` 的分頁邏輯 | X11 版用 `XCreateWindow(OverrideRedirect)` + `cairo_xlib_surface_create`；借 B34 的 layout 算式 |
| 10 | **Mode 切換**：偵測 `Ctrl+Space`（在 KeyPress 事件、state 含 CtrlMask）→ 送 `SetChineseMode { chinese: <toggle> }` | fcitx5 走 fcitx core 的 mode key | `switching::detect_switch`（B35 已改純函數）；daemon 端 `ServerMessage::ModeChanged` 回推 | 借 Wayland adapter 的 `ctrl_held && is_space` 分支 |
| 11 | **Engine 切換**：偵測 `Ctrl+Shift`（KeyPress、CtrlMask+ShiftMask）→ 送 `NextEngine` | — | `Crates/hukiime-socket/src/server.rs:184`；Wayland `ctrl_held && is_shift` 分支 | |
| 12 | **Key 事件路由**（XIM 端版本，Wayland 14 分支的 X11 對應）： | | Wayland adapter `hukiime-wayland/src/lib.rs:630-805` 14 分支為藍本 | |
| 12a | Ctrl/Alt combo（非 Ctrl+Space / Ctrl+Shift）→ **forward**（`XSendEvent`） | Wayland `ctrl_held \|\| alt_held` 分支 | | |
| 12b | **Shift 单独 tap** → **不送**（XIM 收不到，直接 forward） | Wayland 送 daemon；XIM **改為 forward** | — | 行為差異，須在文件講明 |
| 12c | 英文模式 + 任何 key → forward | Wayland `!chinese_mode` 分支 | | |
| 12d | 中文模式 + root/selkey → **送 daemon** `KeyEvent { key, modifiers }` | Wayland 中文分支 | 借 B25/B29/B30 的 engine 端邏輯（daemon 已處理）| |
| 12e | 中文模式 + control key（BS/Enter/ESC/Del/Space）+ **composing** → 送 daemon；`composing` 判定 = 本地 `preedit_started == true` | Wayland `composing` flag | 借 Wayland `state.composing` flag | |
| 12f | PgUp / PgDn → 送 `PageUp`/`PageDown`（B 20 分頁） | Wayland `keycode 104/109` 分支 | | |
| 12g | 其他（arrows/Tab/Caps...）→ forward | Wayland `forwarded_keys` 分支 | | |
| 13 | **Sticky routing**：KeyPress 時決定 routing（forward 或 daemon）存 HashSet，KeyRelease 跟從同一 routing（借 Wayland）| Wayland `forwarded_keys: HashSet<u32>` line 556 | 直接搬 | 防 KeyRelease 走不同路徑造成 app 端 state 錯亂 |
| 14 | **Auto-repeat 偵測**：client 可能 open `XkbSetDetectableAutoRepeat` 也可能沒開；hukiime-xim 要**只送 initial press**（跟 Wayland daemon 只收 initial press 一致）| fcitx5 `updateAutoRepeatState` line 364-402（timestamp + last_release 判斷）| Wayland `keys_down: HashSet<u32>` | 借 fcitx5 的 timestamp 邏輯，比 Wayland 簡單（X 直接給 `time` field）|
| 15 | **Socket batch 讀取**：B36 reply-marker protocol（`Reply` 首行 / push / `None` sentinel）| 無（hukiime 自訂） | `SocketClient::send/read_reply/drain_pushes`（`hukiime-wayland/src/lib.rs:143-230`） | **建議抽 crate** `hukiime-socket-client`（Rust 版已有，C 版要自己寫）—— or 直接 C 重寫（`read_line` + `read_batch` + `drain_pushes` 共 ~60 行 C） |
| 16 | **Daemon 主動 push**（B35 shared mode flip / B28 hot reload）→ adapter 要 `drain_pushes` 並 apply | 無 | 同上 `drain_pushes` | 借 B36 已驗證的 wire format |
| 17 | **Socket 重連**：daemon 重啟後 lazy 重連 + 依 `Activate` 重新同步 `Config` | 無 | `SocketClient::reconnect`（`hukiime-wayland/src/lib.rs:221-230`）| |
| 18 | **Keysym 翻譯**（X keycode → char）：X 端用 xkbcommon `xkb_state_key_get_one_sym`，比 Wayland 的 evdev 映射多一層 | fcitx5 `XCB_XIM_FORWARD_EVENT` line 613-665（`xkb_state_update_mask` + `xkb_state_key_get_one_sym`） | Wayland `linux_keycode_to_char` 是 evdev→char，X 端改用 xkbcommon；**兩套都要保留**（Wayland adapter 不動）| X 端 `XkbKeyCode → keysym`，再 `keysym → Rust char`（借 fcitx5 line 638-644 模式）|
| 19 | **Compound Text 編碼**：commit/preedit 送 app 時依 client 宣告的 encoding（COMPOUND_TEXT vs UTF8_STRING）擇一 | fcitx5 `commitStringImpl` line 409-417（`useUtf8_` 判斷 + `xcb_utf8_to_compound_text`） | 無 — 全新 | 借 fcitx5 line 522-536 的 utf8 ↔ compound 切換 |
| 20 | **多 X server**：每個 X display 一個 hukiime-xim 实例（fcitx5 用 `servers_` map by name）| fcitx5 `XIMModule` line 52 `servers_` map | 無 — 全新 | 多 monitor 場景，X11/XWayland 並存時各走各的 |
| 21 | **im-config 註冊**：`hukiime-xim.imconfig` + `hukiime-xim.anthology` 讓 `im-config -m hukiime` 可選 | — | 參考 GTK3 的 `gtkimmodules.anthology` 格式 | |
| 22 | **systemd user service**：`hukiime-xim.service`（After=hukiimed）| — | 借 `hukiime-wayland.service` 的 `ExecStopPost=/bin/sleep 0.5`（Known Issue #2）| |

## 5. M1 範圍（先做這些）

**必做**（#1–#6, #8–#13, #15–#18, #21–#22）：
- XIM server 註冊 + 兩組 style 宣告
- IC 生命周期（activate/deactivate）
- Key 路由（14 分支 X11 版）+ sticky routing + auto-repeat
- Preedit Position（畫進 app 視窗）
- Commit
- 候選視窗自畫（X11 視窗 + cairo，借 B34 layout）
- Mode / Engine 切換（Ctrl+Space / Ctrl+Shift）
- B36 reply-marker socket batch（C 重寫 ~60 行）
- im-config + systemd

**M1 不做**（M2 或跳過）：
- #7 Preedit Callbacks 自視窗（多數 app 支援 Position；fallback 視窗等有需要再做）
- #21 status 視窗（XCB_XIM_STATUS_AREA）

## 6. 風險清單

| # | 風險 | 緩解 | 影響 |
|---|---|---|---|
| R1 | **XIM server C API 不是公開標準**（IMdkit bundle 是 X 內部的，Debian 不包裝）| 自 bundle（gcin/Ime/xim-tools 都這麼做），或用 `xcb-imdkit` header（`xcb-imdkit-dev` Debian 有）| 中：多 50-100 行 C 維護成本 |
| R2 | **Compound Text 編碼的 CJK 字寬/基線** | 借 `im-hukiime.c` 的 cairo 排版（行高 1.4×font、CJK 字寬 = font size）| 低 |
| R3 | **xkbcommon 對 keysym 的翻譯跟 evdev 不一致**（例如 dead key）| M1 用 US 鍵盤 + 簡單 keysym；死鍵（`XK_dgrave` 等）M2 再處理 | 低（繁體使用者死鍵使用率低）|
| R4 | **Wine/XWayland 的 app 可能不宣告 XNPreeditPosition**（只宣告 `XNPreeditCallbacks`）→ M1 不做 Callbacks 時這類 app preedit 不可見 | 偵測 negotiated style，若只 Callbacks 則「preedit 不畫、只 commit 文字」（功能退級但不出錯）| 中：這類 app 體驗差但可用 |
| R5 | **XIM 端收不到 solo Shift release**（push 模型限制）| 文件明講 XIM 端只支援 Ctrl+Space 切 mode；GTK3/Qt6/Wayland 照舊支援 solo-shift | 低（UX 差異，非 break）|
| R6 | **候選視窗跟 Wayland compositor 的 z-order 搶**（X11 override-redirect 視窗在 Wayland 下可能被 hide）| M1 只在 X11 環境用（`$WAYLAND_DISPLAY` 空才啟動）；XWayland app 的候選視窗走 X server 自己管 | 低 |
| R7 | **多 daemon socket 並存**（GTK/Qt/Wayland/XIM 同時連 daemon）| B20 per-client 自動處理；XIM 端每個 IC 一條 socket 連線，同 GTK3 模式 | 低 |
| R8 | **fcitx5 的 XCB 版 API 跟 Xlib 版不完全一樣**（fcitx5 用 `xcb_im_*`，我們用 `XIM_*` Xlib 版）| 結構照抄、API 換成 Xlib 標準（`XCreateIC`/`XSetICValues`/`XmbLookupString`）；opcode 相同 | 中：API 名稱不同，邏輯相同 |
| R9 | **C ↔ Rust 跨語言的 batch 協議細節**（`None` sentinel、`Reply` marker）| 借 B36 已驗證的 wire format；C 端 `read_line`+`read_batch` 共 ~60 行；**加 unit test**對 C/Rust 兩端 byte-level 比對（借 `hukiime-socket` 的 2 個 wire-format test 的測試思路）| 低 |
| R10 | **X 事件迴圈要跟 socket 讀取交錯**（不能 block 在任一）| `select()` / `poll()` 同時 watch X fd + socket fd；或拆兩 thread（socket thread + X main loop thread）| 中：M1 建議單 thread + `select`（借 fcitx5 `XImLogFunc` 之外的 event loop 模式）|

## 7. 驗收標準

- [ ] `XMODIFIERS=@im=hukiime gtk3-app`（gtkwave / gedit）能打出 Dayi 中文
- [ ] `XMODIFIERS=@im=hukiime xterm` 能打出中文（xterm 宣告 Position）
- [ ] `XMODIFIERS=@im=hukiime xterm`（若 xterm 只宣告 Callbacks）→ 文字 commit 成功、preedit 不畫（R4 退級）
- [ ] `Ctrl+Space` 切中英，app 端收到 correct 文字
- [ ] `Ctrl+Shift` 切 engine，app 端收到 `EngineChanged`
- [ ] 候選視窗（10 候選直向列表）跟隨 cursor 定位，滑鼠 selkey 可選
- [ ] `=` 進 extend mode 打 `=-`/`=--` 出正確候選（B25/B30 在 XIM 端生效）
- [ ] B28 hot reload（改 `.cin` 不改 daemon）在 XIM app 端即時生效
- [ ] B35 shared mode（tray 切 zh/en）在 XIM app 端即時生效
- [ ] 同一 desktop 同時開 GTK3 app + XIM app，兩者 buffer 獨立（B20）
- [ ] 5 分鐘穩定（無 X server 斷線、無 socket 斷連）

## 8. 工作量粗估

| 子任務 | 行數 | 天 |
|---|---|---|
| XIM server 註冊 + IC 生命周期 | ~150 | 0.5 |
| Key 路由 14 分支 + sticky + auto-repeat | ~200 | 1 |
| Preedit Position + Commit | ~100 | 0.5 |
| 候選視窗自畫（cairo）| ~250 | 1 |
| Mode/Engine 切換 + socket batch | ~100 | 0.5 |
| im-config + systemd + Makefile | ~50 | 0.25 |
| Bug-fix + 邊界 + 測試 | ~100 | 1 |
| **合計** | **~950 行 C** | **~5 天** |

比 GTK3/Qt6 adapter 高（那兩支借 framework 畫 UI，XIM 自畫 cairo 視窗 + X 事件迴圈），比 Wayland adapter 低（Wayland 已有 popup 規範 + zwp 協議，XIM 要自己處理 X 視窗 + event loop）。

## 9. 不做 / 跳過的（明確說明）

- **不做私有 protocol**（gcin 路徑 — 封閉生態，X11 app 要改連結 gcin lib 才能用，Wine/XWayland/自寫 app 都用不了）
- **不做 solo-shift toggle**（push 模型物理上收不到）
- **不做 X11-only 的 C 移植**（不用 Rust FFI — X server API 是 C-only、IMdkit server 無 Rust binding，C 直鏈最省事）
- **不做 Preedit Callbacks 自視窗**（M2 視需要）
- **不做 XCB_XIM_STATUS_AREA**（status 視窗，UX 次要）

---

*本計畫文件可作為實作藍圖。實作時建議按 §7 驗收標準逐項打勾；每完成一個 §4 行，回 `STATUS.md` 加一條 `[x]` 進度。*
