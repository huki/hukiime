# 開發狀態追蹤

更新時間：2026-09-16（B37 修復：tray 開機閃「?」圖示 — tray 先查再註冊 + daemon 先 bind socket 再 load bank；重啟後立即正常）

> 完整 bug 說明與修復建議見 `AGENTS.md` 的「Pending Fixes」章節。
> 此檔只記錄**進度**：`[ ]` 待做 / `[~]` 進行中 / `[x]` 完成 / `[!]` 擱置（附原因）

## 修復項目追蹤

### 高優先
| ID | 項目 | 狀態 | 備註 |
|---|---|---|---|
| B1 | `crate::PORT` 未定義（Windows 編譯斷裂） | [x] | `lib.rs` 加 `pub const PORT: u16 = 51423;`；Linux 編譯驗證通過 |
| B2 | 失焦/聚焦/切換不清分頁狀態 → 舊候選被 commit | [x] | `ServerState::reset_composition()` 三處統一 |
| B3 | page>0 selkey 越界錯 commit | [x] | 越界直接回 None 吞掉 |
| B4 | Composing 吞 selkey/root 衝突鍵 | [x] | `handle_composing` selkey 分支先用 `is_valid_prefix` 嘗試延長；ime-core 加 2 個單測（B4 場景 + selkey 無延長吞掉）；16/16 通過（**未 commit**） |
| B5 | Qt6 Ctrl+Space 送 NUL 而非 SetChineseMode | [x] | Ctrl+Space 改送 `set_chinese_mode`；補 `mode_changed` 分支；候選首槽依 `space_is_index0` 顯示（␣ 或 selkey0）；C++ build 通過（**未 commit**）|
| B6 | Wayland adapter 無 socket 重連 | [x] | `SocketClient` 加 `reconnect()`，write 失敗重連+retry；pending 迴圈 lazy connect；重連後依 Activate 重新同步 Config（**未 commit**）|
| B24 | extend-mode（`=` 開頭）selkey 選不到候選 → 清空 buffer | [x] | `ime-core` 移除 `handle_ambiguous()`/`handle_composing()` 的 `!in_extend_mode()` 守門 + 死代碼 `in_extend_mode()`；out-of-range selkey 改「可延長才延長、否則吞掉（保留 buffer）」；`=1`/`=2`/`=3`/`=8`+`'`/`[`/`]`/`-`/`\"` 復選到候選；加 2 個單測；ime-core 20/20、workspace build+test 全綠 |
| B25 | `=--` 打不出 — Ambiguous 的 selkey 優先「選字」而非「續接」 | [x] | `=-`（10 候選）按第二個 `-`（selkey 3→abs 4）落在 10 候選內→選字送出第 5 候選，無法續接 `=--`。`handle_ambiguous()` 把 selkey 選字放在續接前，與 `handle_composing()`（B4 續接優先）相反。修法：改「先續接、無效才選字、皆無則吞掉保留 buffer」，與 B4 一致；`=-`+`-`→延長到 `=--`、`=-`+`'` 仍選字不回歸；加 2 個單測；ime-core 22/22、workspace build+test 全綠 |
| B26 | Android `=-`（實體鍵盤）完全失效 | [x] | `HukiimeIME.handleKey` 只要 `candidates` 非空就對 selkey 做 page-aware commit 攔截、鍵送不到 engine：`=`（候選 `[區]`）+`-`（selkey 3→abs 4）越界→被吞，`=-` 永遠進不去。修法：`ImeEngine` 新增 `can_extend(key)`（buffer-only、無狀態變更，鏡像 handle_composing/handle_ambiguous 的 `is_valid_prefix` 檢查）；Kotlin 攔截條件改 `candidates.isNotEmpty() && !eng.canExtend(key)`，可延長鍵一律交還 engine；加 JNI `canExtend` + `RustEngine.canExtend` + 2 個 ime-core 單測；ime-core 24/24、workspace 全綠（觸控鍵同路徑一併修復）|
| B27 | Android page>0 時 root/selkey 被候選 commit 劫持、無法開新序列 | [x] | 與 B26 同根因：B26 的 `canExtend` 檢查同時覆蓋 page>0 場景——page>0 時 `abs=page*10+idx` 必然落進候選範圍（B3 的錯 commit 劫持），現在任何可延長鍵在 page>0 也會先送 engine 延長/開新序列，只剩真正的選字鍵才 commit |
| B28 | `hukiimed` 改 `.cin`/`.toml`/`engines.toml` 需重啟 | [x] | `ServerState` 改為 `RwLock<Option<Vec<EngineSlot>>>` + version（`install()`/`snapshot()`/`defaults()`）；`ClientState::reload()` 每次讀取（500ms RELOAD_POLL）比對 version，落後則重建引擎（保留本端 zh/en + engine index，剩餘 buffer 先 `Commit`），server 主動推 `commit`+`engine_changed`+`config` 不斷連；`hukiimed.rs` 加 `watch_config` polling task（1s，`fs::metadata` mtime+len，零新依賴）→ `load_slots()`→`install()`，reload 失敗保留舊 bank 下輪重試；`socket_path()` 支援 `HUKIIME_SOCKET` 覆寫；workspace build+test 全綠 + 隔離 daemon 實測（連線上收 `commit a`+`engine_changed 二版`+`config 二版` 不斷線）|

| B29 | 中文模式：≥11 候選翻到第二頁後按 `=`+字母/數字/符號，無 `=X` 延伸（`=` 被吞）| [x] | 根因：該單字（如 `x`，12 候選）處於 **Ambiguous**，`handle_ambiguous` 漏 mode-key 隱含選字分支——`=`（非 selkey）落到 buffer-push → `x=`無效 entry → `do_reset()` 吞鍵，`=1`/`=a` 無法輸入；`handle_candidate_open` 早已有此分支而 `handle_ambiguous` 沒有。修法：在 `handle_ambiguous` selkey 分支前補 mode-key 隱含選字（commit 第 1 候選 + 開新 buffer 續接），與 `handle_candidate_open` 一致；Android（JNI）與 daemon 共用此 engine 一併修復；加 1 個單測 `test_ambiguous_mode_key_implicit_selection`（`x` 12 候選 → `=` 回 `CommitAndCompose`、buffer=`['=']`）；ime-core 25/25、workspace build+test 全綠 |

| B30 | `==`/`===` 候選視窗只出現「區」而非該字真實候選 | [x] | 根因：B29 的 mode-key 隱含選字分支僅以 `!candidates.is_empty()` 觸發、缺延長檢查——`=` 處於 Ambiguous（候選 區 + 更長 `==`）時再按 `=` 走了「commit 區＋再開新 `=`」路徑，而非延長到 `==`（10 候選 ┼＝＝…）。修法：B29 guard 加 `&& !can_extend(key)`——mode key 本身是有效延長時不選字、交給正常 buffer-push 延長；`handle_candidate_open` 不动（該狀態 `can_extend` 恆 false、加 guard 為 no-op）；加 1 個單測 `test_mode_key_extends_same_word`（`=`→`==`→`===` 各回 10 真實候選、非 區）；ime-core 26/26、workspace build+test 全綠、clippy 僅剩既有 collapsible_if |
| B31 | Android 觸控符號頁按 `=` 無法 extend（進頁即被自動切英文） | [x] | 根因：進符號頁（1/2 鈕）會先觸發中/EN toggle→`chinese_mode` 變 false→符號頁上所有鍵走英文路徑、`=` 直接 commit。修法：`DayiKeyboardView` 移除 `symAutoSwitchedToEn` 欄位、KEY_SYM 改純 `symPage = !symPage`，`chinese_mode` 保持不變；shifted 符號（`!` `@` 等）仍經 `shiftedSymbols` 路徑直接 commit；實體鍵盤不受影響 |
| B32 | Qt6 Shift 偵測：① 聚焦後第一次 Shift release 被丟、不切 mode（Known Issue #5）；② combo（Shift+A×N）release 被誤判成單獨 Shift 而多切一次 | [x] | `HukiimeInputContext` 加 `QTimer`(350ms) + `m_tap_pending`/`m_sent_after_arm`：press 時 arm，任一非 Shift 鍵 press → 判 combo 並關 timer，release 一律清 `m_tap_pending`、僅 combo 未觸發才送 sentinel，timer 到期兜底 release 缺席；release/timer 共用守門不雙送；C++ build 綠 + qterminal 實測（單獨 tap 切、combo 不切）|
| B33 | Qt6 候選視窗為單行文字、固定螢幕下方中央 | [x] | 改**直向候選列表**（每候選一列：selkey 標籤＋候選字，依 `space_is_index0` 顯示 ␣ 首槽）+ **跟隨游標定位**——`cursorAnchorGlobal()` 呼叫 `QWidget::inputMethodQuery(Qt::ImCursorRectangle)`（public virtual，各編輯小工具回傳真實游標矩形）後 `mapToGlobal`；無 widget 時 fallback 主螢幕；視窗優先游標下方、越界翻上、clamp `availableGeometry`；`showCandidates(QStringList)` 每次重建 layout；C++ build 綠 + 最小 Qt6 app 實測（初版錨 widget 左下角 → 候選落在行首，改 `inputMethodQuery` 後跟隨游標）。Pitfall：`QT_PLUGIN_PATH` 要指到含 `platforminputcontexts/` 的上層目錄，否則靜默落回系統舊 .so |

### 中優先
| ID | 項目 | 狀態 | 備註 |
|---|---|---|---|
| B7 | Alt 風格未判定「單獨 Alt」 | [x] | 移除 `ToggleKey::Alt` 選項（YAGNI）；adapter 從未接線、接通需改 3 支語言；支援 `shift`/`ctrl+space` |
| B8 | engine 不特判 `'\x00'` 哨兵 | [x] | `TableEngine::process_key()` 入口吸收；ime-core 加 2 個單測 |
| B9 | 英文模式 commit 垂直 tab 字元 | [x] | catch-all 對 `is_ascii_control()` 回傳 `None` |
| B10 | SetChineseMode 同值重送仍清 buffer | [x] | `switching.rs` 同值回 `Passthrough`（no-op）；加 3 個單測 |
| B11 | selkey index 公式 ×4 處 | [x] | `sidecar::abs_index()`；Kotlin 端加鏡像註記 |
| B12 | hukiime-socket 多餘依賴 | [x] | `cin-parser` → `[dev-dependencies]`（僅測試用）；`libc` → `[target.'cfg(unix)'.dependencies]` |
| B13 | load_slots 吞掉 toml 解析錯誤 | [x] | engines.toml 為唯一權威來源：解析錯誤硬失敗；空檔案/全部載入失敗也 fail loudly（不再靜默 fallback 到 CLI args） |
| B14 | hukiime-ctl 重複 add / remove 殘留 | [x] | `add` 偵測已註冊同路徑 → bail 提示 remove；`remove` 只刪 tables dir 內且未被其他 engine 引用的檔案（原始 .cin 不刪） |
| B15 | 生產路徑 eprintln! 候選日誌 | [x] | 移除 ShowCandidates 兩處 dump；連線/解析等維運日誌保留 |
| B16 | 死配置（maxkey/auto_full_up/endkeys） | [x] | 三者解析後從未使用：移除字段+解析+接線；`%maxkey`/`%endkey` 改忽略，既有 toml 鍵仍正常解析（serde 預設忽略未知鍵） |
| B17 | Android JNI double-free 風險 | [x] | Rust 端 `FREED` 記錄已釋放指標使 destroy 冪等；Kotlin `RustEngine` 改 `AutoCloseable`，`Cleaner`（Holder 模式）GC 兜底 + `CleanerHolder→Companion.destroyNative` 靜態釋放；`close()`/Cleaner 雙路徑皆安全 |
| B18 | Android /sdcard auto-import 失效 | [x] | 改讀 `getExternalFilesDir(null)`（app 專屬外部目錄，免權限、不受 scoped storage 限制，TV `adb push` 仍可用）；移除 `READ_EXTERNAL_STORAGE` 權限 |
| B35 | 中文模式被「tray 切」回來後打不出中文（Wayland adapter 收不到跨 client 的 ModeChanged）| [x] | 兩根因：**(a) daemon 雙送** `set_chinese_mode()` 在 watch publish 一次 + response batch 又帶一份 `ModeChanged` → 同 flip 兩份 `[ModeChanged,None]` → 客戶端讀到第一份 None 斷批，第二份滯留 → 下封 `send()` 錯位一格的**永久協議 desync**；**(b) adapter 只 poll Wayland fd**，收不到 daemon 主動 push → `chinese_mode` 不更新、鍵全走 vk 英文。修法：模式改**全域共享**（`ServerState.chinese_mode: AtomicBool` + `watch::Sender/Receiver`，B20 的 per-client mode 併入共享、`switching.rs` Refactor 為純函數 `detect_switch`）；daemon line-read 分支記 `prev_mode`/`carried_mode`，`send_batch` 後見「翻轉**且**本封已帶 `ModeChanged`」就 `borrow_and_update()` 吃掉那次觸發（Deactivate-FW 靠此 push、不能盲吃）；`main loop` 改 `tokio::select!` biased：`mode_rx.changed()` 優先 → 主動 push `[ModeChanged,None]`；adapter 加 `reader_fd()`/`read_until_sentinel()`/`drain_pushes()`（`poll(fd,0)` 門控、整 batch 邊界安全），主迴圈同時 poll Wayland fd + daemon sock fd，sock POLLIN → drain+apply 於第二次 dispatch 前；`ImeState::apply_response()` 抽出回應 match（`ModeChanged` 去重）；`b20_mode_is_per_client` 翻轉為 `b20_mode_is_shared`（單 IME 狀態，fcitx/ibus 慣例）；workspace build+test 全綠 + 安裝後實測 OK |
| B37 | Tray flashes the red "?" disconnected icon on boot (waybar fetches `icon_pixmap` at SNI registration, before the first status poll lands — first frame is always the initial `connected:false`; compounded by the daemon socket not existing until `load_slots()` finished) | [x] | **Fix 1 (tray):** `main()` now runs a bounded pre-registration `query_status()` retry loop (8 × 250 ms) *before* registering with the SNI watcher, so the first icon waybar fetches already reflects the daemon (中/EN); a genuine daemon-down keeps the "?" (intended warning) and the poll loop recovers it; extracted `disconnected_state()` helper shared by both the initial state and the poll-failure path. **Fix 3 (daemon):** `ServerState::new_empty()` (no bank yet) → `early_bind()` (unix `UnixListener` / windows `TcpListener`) binds the socket the instant the daemon starts → `spawn_blocking(load_slots)` → `install()`, so clients that connect during the brief `.cin`/`.toml` parse queue on the listener instead of getting `ECONNREFUSED`; `spawn_blocking` is required because `#[tokio::main]` is current-thread (a blocking parse on the async task would stall the runtime and the socket would never come up first); `process_message` gained an empty-bank guard returning a lone `None` (no `slots[cur]` panic, no desync, reply/none batch invariant intact — normal reply path is `is_reply=true`). `run_server()` now receives the pre-bound listener. `cargo build`+`cargo test --workspace` green (ime-core 26, hukiime-socket 10, tray 1); release built + installed + `hukiimed`/`hukiime-tray` restarted, first boot frame is now correct |
| B36 | 每按一鍵回應遲一鍵（push batch 被誤當 reply → 永久 off-by-one 協議錯位；B35 根因 b 的正式解法）| [x] | 協議層引入 **reply marker**：`ServerMessage` 加 `Reply`（`{"type":"reply"}`）unit variant。每份 server→client 傳輸都是 batch（結尾 `{"type":"none"}`）— **reply batch** 首行 `reply` marker→payload→`none`；**push batch** 無 marker→payload→`none`。client 讀整 batch，遇 push 先 apply 再**繼續等**，讀到 reply（首行 marker）才停 → push 永不被誤當 reply。daemon `send_batch(writer,msgs,is_reply)` 4 call site 分類（reload/mode push→false、parse-error/reply→true，payload 濾 `None`/`Reply`）；Wayland `read_reply()`（block 到 reply）+`drain_pushes()`（poll 門控）；GTK3 `read_and_apply_reply()`；Qt6 `readOneBatch(bool*)`（is_reply 依**首行**而非首 chunk 判斷）+`sendMessage` loop、移除 dead `socketHasData()`。2 個 wire-format byte-level test（`tokio::io::duplex`）；workspace build+test 全綠、gcc/cmake 無警告、clippy 無新警告 |
| B34 | GTK3 候選視窗仍為單行 label（與 Qt6 B33 / Wayland 直向列表不一致） | [x] | `im-hukiime.c` 候選視窗由單一 `GtkLabel` 改**直向列表**（`GtkBox` vertical，每候選一列 selkey 標籤＋候選字）；slot 顯示仍依 `space_is_index0`（slot 0=␣）；`candidate_window_show()` 每次 clear+重建、clamp monitor geo、游標下方/越界翻上；`set_cursor_location` 抽出共用 `candidate_window_position()` 去重；`gcc -Wall -Wextra` 編譯無警告、workspace build+test 全綠 |

### 低優先
| ID | 項目 | 狀態 | 備註 |
|---|---|---|---|
| B19 | %selkey 解析未過濾空白 | [x] | `rest.chars().filter(!is_whitespace)`；加 1 個單測（`%endkey` 已於 B16 移除，不適用） |
| B20 | 無 active-client 追蹤 | [x] | 完整 per-client（per-connection）狀態：`ServerState`→唯讀共享模板，每連線獨立 `ClientState`（buffer/候選/分頁/模式/引擎）；`ImeEngine` 加 `Sync`+`clone_box()`；`Clone` on `SidecarConfig`/`CinTable`/`TrieNode`；移除 `Mutex`；2 個 server.rs 單測 + workspace 全綠 |
| B21 | config_dir() fallback /tmp | [x] | `config_dir()`/`tables_dir()` 改回 `anyhow::Result`；HOME 未設時明確報錯（不再靜默 fallback /tmp） |
| B22 | ime-core 無單測 | [x] (partial) | 16 個單測已補（B4 場景 + enter/delete/backspace/trait object）|
| B23 | Android 多 ABI / loadLibrary 防錯 | [x] | 補建 x86_64（模擬器）+ 重編 arm64-v8a/armeabi-v7a（minSdk 26→21 一致化），jniLibs 三 ABI 齊備；`loadLibrary` try/catch 延遲失敗 + `HukiimeIME` 以 `rustEngineOrNull` 包住 JNI 呼叫，.so 缺失不再 onCreate 崩潰 |

## 已完成（2026-08-30 session, 下午）
- [x] B17 Android JNI double-free（Rust `FREED` 冪等 + Kotlin Cleaner/Closeable，實測 JNI 符號綁定）
- [x] B23 多 ABI（x86_64 補建，三 ABI jniLibs）+ `loadLibrary` 防錯 + `rustEngineOrNull` 防崩潰
- [x] B18 Android auto-import 改讀 `getExternalFilesDir(null)`（TV `adb push` 仍可用；移除 `READ_EXTERNAL_STORAGE`）

## 已完成（2026-08-30 session, 下午 2）
- [x] B25 `=--` 打不出（Ambiguous selkey 選字優先 → 改續接優先，與 B4 一致；含實測推導 + 2 個單測）

## 已完成（2026-08-31 session, 2）
- [x] B26 Android `=-`（實體鍵盤）失效 + B27 page>0 selkey/root 被候選 commit 劫持（同根因同修復：`handleKey` selkey 攔截前先用 `eng.canExtend(key)` 判定；可延長鍵交還 engine；`ImeEngine::can_extend()` + JNI `canExtend` + Kotlin `RustEngine.canExtend` + 2 個 ime-core 單測；ime-core 24/24、workspace build+test 全綠；觸控鍵同路徑一併修復）

## 已完成（2026-09-01 session, 2）
- [x] B31 Android 觸控鍵盤符號頁按 `=` 無法進入 extend（被自動切成英文）：`DayiKeyboardView` 移除 `symAutoSwitchedToEn`，KEY_SYM 改純 toggle，`chinese_mode` 保持不變

## 已完成（2026-09-01 session）
- [x] B28 `hukiimed` 熱重載：`ServerState` 熱換引擎庫（`install`/`snapshot`/version）+ `ClientState::reload()` 依版本自同步（保留本端 zh/en + engine index、先 commit 剩餘 buffer）+ 主動推 `commit`/`engine_changed`/`config` 不斷線；`hukiimed.rs` `watch_config`（1s polling，mtime+len，零新依賴）→ reload 失敗保留舊 bank；`socket_path()` 加 `HUKIIME_SOCKET` 覆寫。3 個 server.rs 新單測；workspace build+test 全綠；隔離 daemon 實測通過
- [x] B29 中文模式 Ambiguous 狀態 `=`+字母/數字/符號 → `=X` 延伸被打斷（`=` 被吞）：`handle_ambiguous` 補 mode-key 隱含選字分支（與 `handle_candidate_open` 一致）；Android（JNI 共用 engine）與 daemon 一併修復；1 個 ime-core 新單測；ime-core 25/25、workspace build+test 全綠
- [x] B30 `==`/`===` 候選視窗只出現「區」而非該字真實候選：B29 guard 補 `&& !can_extend(key)`，mode key 有效延長時不選字、改走 buffer-push；Android + daemon 共用 engine 一併修復；1 個 ime-core 新單測；ime-core 26/26、workspace build+test 全綠

## 已完成（2026-09-01 session, 5）
- [x] B33 Qt6 候選視窗：單行 QLabel + 固定螢幕下方中央 → **直向候選列表 + 跟隨游標定位**。`showCandidates(QStringList)` 每候選一列（selkey 標籤＋候選字，`space_is_index0` 時首槽 ␣），`Qt::Popup` 深底淺字圓角；`cursorAnchorGlobal()` 以 `QWidget::inputMethodQuery(Qt::ImCursorRectangle)` 取真實文字游標矩形（初版用 widget 左下角 → 候選永遠在行首，不跟游標；Wayland 路徑正常是因 compositor 用 `set_cursor_rectangle`），改後實測跟隨；無 widget 時 fallback 主螢幕下方；視窗游標下方／越界翻上／clamp `availableGeometry`；`handleResponse` 收集 raw 候選、標籤邏輯移到 view；C++ build 綠 + 最小 Qt6 線編輯 app 實測直列與游標定位正確（qterminal 同路徑）

## 已完成（2026-09-01 session, 3）
- [x] B32 Qt6 實體鍵盤 Shift 偵測：修 Known Issue #5（聚焦後第一下 Shift 不切 mode）+ combo 誤觸發（Shift+A×N 放開多切一次）。`HukiimeInputContext` 引入 `QTimer`（350ms）+ `m_tap_pending`/`m_sent_after_arm`：press arm、非 Shift 鍵 press 判 combo 關 timer、release 一律清 pending 且僅 combo 未觸發才送 sentinel、timer 兜底 release 缺席；C++ build 綠 + qterminal 實測（單獨 tap 切 mode、combo 不切），Rust workspace build + test 全綠

## 已完成（2026-09-02 session, 2）
- [x] B35 中文模式被「tray 切」回來後打不出中文：(a) daemon 對同一 flip 雙送 `ModeChanged`（watch push + response 各一份）造成客戶端協議錯位；(b) Wayland adapter 主迴圈 `poll` 只看 Wayland fd，daemon 主動 push 的跨 client 模式變更永不讀取。修法：**zh/en 模式改全域共享**（`ServerState.chinese_mode` + `watch` channel，`SwitchingManager` 併入 `detect_switch` 純函數）；daemon `tokio::select!{biased}` 讓 client 任務能收到「其他 client 翻模式」的 push、並在「本封回應已帶 ModeChanged 且確實翻轉」時 `borrow_and_update()` 吃掉雙送；adapter 加 `drain_pushes()`（非阻塞、整 batch 邊界）＋ 同時 poll Wayland fd 與 daemon sock fd，drain 出的 push 在第二次 dispatch 前先 `apply_response()`；`ModeChanged` 端去重（`chinese != self.chinese_mode`）+ `pending_popup` 不重複設。`b20_mode_is_per_client` 測試翻轉為 `b20_mode_is_shared`（單 IME 狀態慣例，與 tray 行為一致）；workspace build+test 全綠，安裝後實測（tray 翻模式 → 打字端即時切回中文、無 desync）通過

## 已完成（2026-09-02 session）
- [x] B34 GTK3 候選視窗由單行 label 改**直向候選列表**（每候選一列：selkey 標籤＋候選字，`space_is_index0` 時首槽 ␣），與 Qt6 B33 / Wayland 對齊；`candidate_window_show()` 每次 clear+重建、維持游標定位與 monitor clamp，`set_cursor_location` 抽出共用 `candidate_window_position()` 消除重覆定位碼；`gcc -Wall -Wextra` 編譯無警告、cargo build+test 全綠

## 已完成（2026-08-31 session）
- [x] B20 per-client（per-connection）狀態：`ServerState` 改為唯讀共享模板，每條 socket 連線獨立 `ClientState`（buffer/候選/分頁/模式/引擎）；`ImeEngine` 加 `Sync`+`clone_box()`，`SidecarConfig`/`CinTable`/`TrieNode` 加 `Clone`；server 移除 `Mutex`（一 task 一 client）；2 個 server.rs 單測（跨 client buffer 獨立 + 跨 client 模式獨立）；workspace build+test 全綠

## 已完成（2026-08-30 session）
- [x] B24 extend-mode（`=` 開頭）selkey 選不到候選 → 清空 buffer（`=1`/`=2`/`=3`/`=8` 等；`ime-core` 移除 `in_extend_mode()` 守門 + 死代碼，out-of-range selkey 吞掉保留 buffer；含實測 + 2 個單測）
- [x] B14 `hukiime-ctl` 重複 `add` / `remove` 殘留（含實測：重複 add 被擋、外部 .cin 不受 remove 影響）

## 待做（2026-09-12 session）— [~] 進行中
- [~] **XIM server support**（Wine/XWayland/GTK3/Qt4 等 X11 app）— 全新並列 adapter `crates/xim-immodule/`，零改 daemon/ime-core/既有 adapter
  - [x] M1 PoC：XIM registration、IC lifecycle、event dispatch、commit "hi"、passthrough——E2E 驗證通過
  - [x] `im-hukiime-xim.c` v2（590 行）：routing 對齊 GTK3 `filter_keypress`、B36 socket 協議（reply-marker + push/None-sentinel）、Shift tap NUL 哨兵、Ctrl+Space toggle、Ctrl/Alt combo passthrough；`gcc -Wall -Wextra` 編譯無警告
  - [x] Imdkit sync 協議完全確認：client 端對每一則 `SYNCHRONOUS` 訊息自動回 `sync_reply`（`clientprotocolhandler.c` 三處 auto-ack）；server 端 `use_sync_mode=true` / `use_sync_event=false`；`client->sync` 只在 IM→client passthrough forward 時被設（`imdkit.c:846`）、`_xcb_im_handle_sync_reply`（`protocolhandler.c:828`）解鎖——pump X 事件即過、無死鎖
  - [x] `test_xim_client.c`：程式化 E2E client（不需 xdotool/GUI），5 個 scenario（S1 Ctrl+C→forward、S2 Shift tap→press forward+release NUL、S3 h→commit/preedit、S4 Ctrl+Space→consumed toggle、S5 h→complementary path），用 `imdkit` client 庫 + `xcb_create_nested_list` 建 IC + `set_ic_focus`；pump `xcb_poll_for_event` + `xcb_xim_filter_event` 讓 auto-ack 回流
  - [x] Makefile 加 `test_xim_client` + `all` target（`make` 一次編出兩支 binary）
  - [x] E2E 實測：S3/S5 一個 commit、一個 preedit 兩條路都走通（`create_ic` retry loop + 不可 NULL 的 callback 兩坑已解）
  - [x] **CJK 亂碼修復**：XIM commit 走 byte-level 協定、`xcb_im_commit_string`（imdkit）不代轉碼。X11 client 端（xterm/Wine）預設 COMPOUND_TEXT，原「送裸 UTF-8」被當單字元解 → 中文全糊。修法：adapter 宣告 `{UTF8_STRING, COMPOUND_TEXT}`、在 `xim_cb` 收 `XCB_XIM_ENCODING_NEGOTIATION` 記下 client 選的 encoding（`g_chosen_im_enc`），`wire_encode()` 送 commit/preedit 前依協商結果轉（UTF8 直送、CT 用 `xcb_utf8_to_compound_text`、XLC 失敗回退裸 UTF-8 保底 ASCII）；`main()` 加 `xcb_compound_text_init()`。imdkit 內建表（`lcUniConv/*.h`）非依賴 `/usr/lib/X11/locale`，XLC 純 escape 規范、charset 無關。一致性：GTK3/Qt6/Wayland 全程 Unicode/UTF-8 straight，無此 bug；**XIM 路徑專屬**。xterm 實測 CJK 正常
  - [x] **編輯鍵（BS/Space/Del/Tab）routing 調查**（2026-09-12）：回報「打中文字後按 BS/Space/Del/Tab 刪字」。追 server log（`/tmp/ramdisk/xim-server.log`）證實：打字（se8→黃、s 8 ; 8→頌…）全正確 commit；編輯段 BS×3/Del/←/Space×8/Tab×2 皆命中 `route_press` gate `im-hukiime-xim.c:438` 的 `!(chinese_mode && composing)` → **`forward()` 回 app**（commit 後 `composing=false`），daemon 無 RESET/COMMIT/PREEDIT 跟隨。**判定：非 bug** — commit 之後這些鍵本就歸 app 端正常編輯（BS 退字、Space 插空格、Del 刪字、Tab 插 tab），hukiime 不介入。待釐清使用者期望（見下）
   - [x] **次日結論**（2026-09-13）：使用者確認「app 正常編輯即可」（forward 回 app 正確、不需退整字重組）——上條「非 bug」判定定案
   - [x] **編輯鍵 idle forward E2E 驗證**（2026-09-13）：`test_xim_client.c` 加 `editing_key_scenarios()`（先送 ESC 讓 daemon `engine.reset()`→`Reset` 清 composing，再驗 BS 22/Space 65/Del 119/Tab 23，每鍵 assert press+release 各 1 筆 forward=共 2）。4 鍵全 2 forwards 通過。踩坑：BS press 曾在緊接 S5（留下 composing='h'）後測出「只 1 筆」——**測試序**問題非 adapter bug（composing=true 時 BS 按設計進 daemon 清 composing）；另加 `setvbuf(stdout,_IOLBF)` 修 stdout 全緩衝造成 stderr 跑到 stdout 前、輸出亂序
   - [ ] 候選視窗（`show_candidates` 目前只 log 不彈窗；盲打階段先跳過）
  - 技術計畫：`docs/xim-impl-plan.md`（M1 function 對照表 + 風險 R1–R10）；決策：採 fcitx5 5.1.21 `src/frontend/xim/` 藍圖、**不用** gcin 私有 wire、XIM 端放棄 solo-shift（push 模型物理收不到 release 事件）、只支援 Ctrl+Space

## 已完成（2026-08-28 session）
- [x] 全檔代碼審視（11 crates + Android Kotlin，三批次並行）
- [x] 上述 bug 逐一驗證（非推測）
- [x] `CLAUDE.md` → `AGENTS.md`（`CLAUDE.md` 改為 symlink）
- [x] 本檔建立
- [x] B7–B10 修復（移除 `ToggleKey::Alt`、`'\x00'` 哨兵、英文模式控制字元、SetChineseMode 同值 no-op），含新增單測
