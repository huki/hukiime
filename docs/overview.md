# hukiime 架構總覽

## 概念

hukiime 是一個不依賴 fcitx5/ibus 的獨立輸入法框架，目標是跨平台（Linux / Android / Windows / macOS）。
核心引擎（輸入法邏輯）與平台層（鍵盤事件、UI）完全分離。

---

## Linux 版

### 元件一覽

```
App (GTK3)          App (Qt6)           App (foot / firefox)
    │                   │                       │
GTK_IM_MODULE       QT_IM_MODULE         zwp_input_method_v2
im-hukiime.so   libhukiime-qt.so         hukiime-wayland
    │                   │                       │
    └───────────────────┴───────────────────────┘
                        │ Unix socket
                   hukiimed  ←──── hukiime-ctl（管理引擎清單）
                        │
                  ImeEngine trait
                        │
              TableEngine（大易等 .cin 表格引擎）
              ChewingEngine（未來：libchewing）
```

### 各元件說明

| 元件 | 位置 | 說明 |
|------|------|------|
| `hukiimed` | `crates/hukiime-cli/src/bin/hukiimed.rs` | 主 daemon，管理引擎狀態、處理所有 client 連線 |
| `hukiime-wayland` | `crates/hukiime-cli/src/bin/hukiime-wayland.rs` | Wayland adapter，實作 `zwp_input_method_v2` |
| `im-hukiime.so` | `crates/gtk-immodule/im-hukiime.c` | GTK3 IM module，給 GTK3 app 使用 |
| `libhukiime-qt.so` | `crates/qt-immodule/` | Qt6 IM plugin，給 Qt6 app 使用 |
| `hukiime-tray` | `crates/hukiime-tray/src/main.rs` | 系統列圖示（SNI 協議），顯示中/英模式 |
| `hukiime-ctl` | `crates/hukiime-cli/src/bin/hukiime-ctl.rs` | CLI 工具，管理 engines.toml |

### Socket 協議

daemon 透過 Unix socket（`/run/user/1000/hukiime.sock`）與所有 client 通訊。

**Client → Daemon：**
- `KeyEvent { key, modifiers }` — 按鍵事件
- `Activate` / `Deactivate` — 焦點進入/離開
- `SetChineseMode { chinese }` — 切換中英文
- `NextEngine` — 切換下一個引擎
- `GetStatus` / `GetEngines` — 查詢狀態
- `PageUp` / `PageDown` — 翻頁候選字

**Daemon → Client：**
- `Commit { text }` — 送出文字到 app
- `Preedit { text }` — 更新組字區
- `ShowCandidates { candidates }` — 顯示候選字（當前頁，最多 10 個）
- `ModeChanged { chinese }` — 模式變更通知
- `Config { selkeys, space_is_index0 }` — 同步 adapter 設定（Activate 時送出）
- `Reset` — 清除組字緩衝
- `None` — 結尾 sentinel（每個 request 的最後一個 response）

### 設定檔

```
~/.config/hukiime/
├── engines.toml          # 引擎清單
├── icons/
│   └── *.png             # 各引擎的自訂圖示
└── tables/
    ├── dayi3.cin         # 輸入法表格（hukiime-ctl add 自動複製）
    └── dayi3.toml        # 輸入法設定
```

**engines.toml 格式：**
```toml
[[engine]]
cin  = "/home/user/.config/hukiime/tables/dayi3.cin"
toml = "/home/user/.config/hukiime/tables/dayi3.toml"  # 可省略
icon = "dayi3"            # 對應 icons/dayi3.png，可省略
```

### 建置與安裝

```bash
# 建置
cargo build --release -p hukiime-cli -p hukiime-tray

# 安裝 binary
sudo cp target/release/hukiimed target/release/hukiime-wayland \
        target/release/hukiime-ctl target/release/hukiime-tray /usr/bin/

# 建置並安裝 GTK3 module
cd crates/gtk-immodule
make && sudo install -m 755 im-hukiime.so \
  /usr/lib/x86_64-linux-gnu/gtk-3.0/3.0.0/immodules/
sudo /usr/lib/x86_64-linux-gnu/libgtk-3-0/gtk-query-immodules-3.0 --update-cache

# 建置並安裝 Qt6 module
cd crates/qt-immodule
cmake -B build -DCMAKE_BUILD_TYPE=Release && cmake --build build
sudo install -m 755 build/libhukiime-qt-immodule.so \
  /usr/lib/x86_64-linux-gnu/qt6/plugins/platforminputcontexts/

# 或直接打包成 .deb
cargo deb -p hukiime-cli
```

### systemd 服務

```bash
# 啟用開機自動啟動
systemctl --user enable hukiimed hukiime-wayland hukiime-tray

# 日常操作
systemctl --user start/stop/restart hukiimed hukiime-wayland hukiime-tray
```

服務檔位於 `/usr/lib/systemd/user/`（安裝後），或 `pkg/systemd/`（原始碼）。

### 各 app 的設定方式

| App 類型 | 設定方式 |
|---------|---------|
| GTK3 app | `GTK_IM_MODULE=hukiime` |
| Qt6 app | `QT_IM_MODULE=hukiime` |
| foot / Firefox | 無需額外設定（原生 Wayland） |
| terminator | Preferences → Profiles → Command → 加入 `GTK_IM_MODULE=wayland` |
| Remmina | 建議 `GTK_IM_MODULE=wayland remmina` 執行 |

---

## Android 版

### 架構

Android 版**沒有 daemon**，引擎直接嵌入 IME service 內，透過 JNI 呼叫 Rust。

```
系統鍵盤事件 / 觸控
        │
  HukiimeIME (InputMethodService)
        │
  DayiKeyboardView ──── CandidateBarView
        │
  RustEngine (JNI)
        │
  libhukiime_android.so
        │
  ime-core / cin-parser / sidecar（Rust）
```

### 各元件說明

| 元件 | 位置 | 說明 |
|------|------|------|
| `HukiimeIME` | `HukiimeIME.kt` | 主 IME service，處理按鍵邏輯、engine 呼叫 |
| `DayiKeyboardView` | `DayiKeyboardView.kt` | 虛擬鍵盤 View，Canvas 繪製，支援符號頁（1/2↔2/2） |
| `CandidateBarView` | `CandidateBarView.kt` | 候選字列，支援滑動翻頁 |
| `RustEngine` | `RustEngine.kt` | JNI bridge，呼叫 Rust 引擎 |
| `SetupActivity` | `SetupActivity.kt` | 首次設定，匯入 .cin / .toml |
| `libhukiime_android.so` | `jniLibs/arm64-v8a/` | Rust 編譯的 cdylib |

### 鍵盤頁面

**主頁（1/2）：**
```
 1  2  3  4  5  6  7  8  9  0
 Q  W  E  R  T  Y  U  I  O  P
 A  S  D  F  G  H  J  K  L  ;
 Z  X  C  V  B  N  M  ,  .  /
[1/2][中/EN][⇧][  大易三碼  ][⌫][↵]
```

**符號頁（2/2）：**
```
 1  2  3  4  5  6  7  8  9  0
 !  @  #  $  %  ^  &  *  (  )
 -  =  '  "  `  ~  [  ]  \  /
 _  +  ;  :  <  >  {  }  |  ?
[  2/2  ][        空白        ][⌫][↵]
```
進入符號頁自動切換為 EN 模式，離開後還原。

### 實體鍵盤模式

連接藍牙鍵盤或 scrcpy `--keyboard=uhid` 時自動切換為精簡模式：只顯示候選字列，不顯示虛擬鍵盤。

### 建置

```bash
# 1. 建置 Rust .so
cargo build --release -p hukiime-android --target aarch64-linux-android

# 2. 複製到 jniLibs
cp target/aarch64-linux-android/release/libhukiime_android.so \
   android/app/src/main/jniLibs/arm64-v8a/

# 3. 建置 APK（需要 JDK 21）
cd android
export JAVA_HOME="/usr/lib/jvm/java-21-openjdk-amd64"
./gradlew assembleDebug

# APK 輸出位置
# android/app/build/outputs/apk/debug/app-debug.apk
```

### 首次使用

1. 安裝 APK
2. 系統設定 → 語言與輸入 → 啟用 hukiime
3. 開啟 hukiime app → 匯入 `.cin`（必要）與 `.toml`（可選）
4. 切換預設輸入法為 hukiime

---

## 引擎設定（Linux）

### 新增引擎

```bash
hukiime-ctl add /path/to/dayi3.cin              # toml 使用內建預設值
hukiime-ctl add /path/to/dayi3.cin /path/to/dayi3.toml
hukiime-ctl add --portal                         # GUI 檔案選擇器
hukiime-ctl list                                 # 列出所有引擎
hukiime-ctl remove 1                             # 移除第 1 個引擎
```

新增時 .cin 和 .toml 會自動複製到 `~/.config/hukiime/tables/`。

### dayi3.toml 常用設定

```toml
[mode]
mode_key = "="          # 進入延伸模式的按鍵

[selection]
selkeys = ["'", "[", "]", "-", "\\", "\"", "{", "}", "_"]
space_is_index0 = true  # 空白選第 0 個候選字

[commit]
auto_commit_single = true   # 只有一個候選字時自動送出
auto_full_up = true         # 保留欄位，尚未實作（目前為 no-op）

[switching]
style = "standalone"        # standalone = 不跟系統模式連動
toggle_key = "shift"        # 切換鍵：shift 或 ctrl+space
default_chinese = false     # 預設英文模式
```

---

## 快捷鍵（Linux）

| 快捷鍵 | 功能 |
|--------|------|
| `Shift` 單按 | 切換中/英文模式 |
| `Ctrl+Space` | 切換中/英文模式 |
| `Ctrl+Shift` | 切換下一個引擎 |
| `PgUp` / `PgDn` | 候選字翻頁 |
| `ESC` | 取消組字 |
