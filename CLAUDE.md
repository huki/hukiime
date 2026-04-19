# hukiime 輸入法框架開發指南

## 專案概述

hukiime 是一個台灣輸入法框架，使用 Rust 開發，支援 Linux Wayland 環境。
目標是做一個不依賴 fcitx5/ibus 的獨立輸入法伺服器，跨平台（Linux/Windows/macOS/iOS/Android）。

作者：Huki（虎崎），主要使用大易三碼輸入法。

---

## 專案結構

```
hukiime/
├── crates/
│   ├── cin-parser/          # 解析 .cin 輸入法碼表
│   ├── sidecar/             # 輸入法行為設定（TOML）
│   ├── ime-core/            # ImeEngine trait + TableEngine 狀態機
│   ├── hukiime-cli/         # 執行檔
│   │   └── src/bin/
│   │       ├── hukiimed.rs          # 主 daemon（socket server）
│   │       └── hukiime-wayland.rs   # Wayland IME adapter
│   ├── hukiime-socket/      # Unix socket protocol（daemon ↔ adapter）
│   ├── hukiime-wayland/     # zwp_input_method_v2 實作
│   ├── hukiime-test/        # 整合測試工具
│   └── gtk-immodule/        # GTK3 IM module（C）
│       ├── im-hukiime.c
│       └── Makefile
```

---

## 架構設計

### 整體流程

```
App（GTK3/Edge）            App（foot/ghostty/GTK4）
    ↓ GTK_IM_MODULE=hukiime     ↓ GTK_IM_MODULE=wayland → zwp_text_input_v3
im-hukiime.so              Hyprland Compositor
    ↓ Unix socket               ↓ zwp_input_method_v2
          hukiimed（daemon）
                ↓
          ImeEngine trait
                ↓
          TableEngine（大易）/ ChewingEngine（未來酷音）
```

### Socket Protocol

**Client → Daemon（ClientMessage）：**
- `KeyEvent { key: char, modifiers: Modifiers }` — 按鍵事件
- `Activate` — 輸入框獲得 focus
- `Deactivate` — 輸入框失去 focus
- `SetChineseMode(bool)` — framework 模式下切換中英文

**Daemon → Client（ServerMessage）：**
- `Commit { text }` — 送出字串到 app
- `Preedit { text }` — 更新組字區
- `ShowCandidates { candidates }` — 顯示候選字
- `ModeChanged { chinese }` — 中英文模式切換通知
- `DeleteSurrounding { offset, nchars }` — 刪除周圍文字（offset<0=Backspace，offset=0=Delete）
- `Reset` — 清空組字區
- `None` — 什麼都不做

---

## 關鍵設計決策

### Sidecar（dayi3.toml）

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

### 大易三碼特殊行為

1. **擴充模式**：`=` 鍵進入，selkey 停止攔截
2. **歧義處理**：有候選字 AND 有更長前綴 → 等待，空白確認碼序
3. **隱含選字**：候選窗開啟時，按有效字根鍵 → 自動選第一個候選，該鍵成為下一個字的第一碼
4. **selkey 與字根衝突**：`'` 同時是 selkey(index 1) 和字根(號)，selkey 優先

### ImeEngine 狀態機

```
Idle → Composing → Ambiguous ⇄ CandidateOpen → Idle
任何狀態 + ESC → Idle
```

### Wayland 注意事項

- **Keycode**：grab 給的是 **evdev code**，不是 X11 keycode，**不要 -8**
- **Done 事件**：Hyprland 版本**沒有 serial 參數**
- **Grab 時機**：在 `Done` 事件裡建立，不在 `Activate` 裡
- **不能阻塞 event loop**：socket 通訊放 pending queue，`blocking_dispatch` 返回後才處理
- **delete_surrounding_text 無效**：terminal 不送 surrounding_text，改用 `zwp_virtual_keyboard_v1` 送真正的 keycode
- **Protocol XML**：用 Hyprland 版本 `/home/huki/Debian-Hyprland/build/src/Hyprland/protocols/input-method-unstable-v2.xml`，需同時包含 `text-input-unstable-v3.xml`

### ghostty 設定

```
# ~/.local/share/applications/com.mitchellh.ghostty.desktop
Exec=env GTK_IM_MODULE=wayland ghostty
```
注意：檔名必須與 `/usr/share/applications/com.mitchellh.ghostty.desktop` 完全一樣才能覆蓋。

---

## 執行方式

```bash
# Terminal 1
cargo run -p hukiime-cli --bin hukiimed -- \
  crates/cin-parser/tests/data/dayi3.cin \
  crates/sidecar/tests/data/dayi3.toml

# Terminal 2
cargo run -p hukiime-cli --bin hukiime-wayland

# GTK3 app
GTK_IM_MODULE=hukiime <app>

# 安裝 GTK3 module
cd crates/gtk-immodule
make && sudo install -m 755 im-hukiime.so \
  /usr/lib/x86_64-linux-gnu/gtk-3.0/3.0.0/immodules/
sudo /usr/lib/x86_64-linux-gnu/libgtk-3-0/gtk-query-immodules-3.0 --update-cache
```

---

## 待辦事項

### 已完成 ✓
- [x] CinParser + TrieNode
- [x] Sidecar schema
- [x] ImeEngine + TableEngine 狀態機
- [x] hukiime-test 整合測試工具
- [x] Unix socket server + SwitchingManager
- [x] GTK3 IM module（im-hukiime.so）
- [x] zwp_input_method_v2（foot/ghostty native Wayland）
- [x] 隱含選字（CommitAndCompose）
- [x] Shift 切換中英文
- [x] Backspace/Delete（via zwp_virtual_keyboard_v1）
- [x] 方向鍵/Tab/Home/End 轉發
- [x] Enter 鍵穿透
- [x] 候選字視窗 Wayland（zwp_input_popup_surface_v2 + cairo）
- [x] 候選字視窗 GTK3（GtkWindow popup）
- [x] ghostty 支援
- [x] Edge 支援

### 短期
- [ ] cursor rectangle（候選視窗跟著輸入游標）
- [ ] systemd user service 自動啟動
- [ ] 翻頁功能（候選字超過 10 個）

### 中期
- [ ] Qt IM module
- [ ] 使用者詞庫
- [ ] xkbcommon 整合（目前 hardcode US 鍵盤）

### 長期
- [ ] 酷音整合（`ChewingEngine: ImeEngine`）
- [ ] Windows TSF / macOS IMKit / iOS / Android

---

## 已知問題

1. **候選視窗位置**：固定在螢幕底部中央，不跟游標
2. **Edge 偶爾不穩定**：`GTK_IM_MODULE=hukiime microsoft-edge` 偶爾造成不穩定
3. **鍵盤佈局**：hardcode US 鍵盤 evdev mapping

---

## 環境資訊

- OS: Debian GNU/Linux forky/sid
- WM: Hyprland 0.54.3
- Rust: 1.93.1 / GTK3: 3.24.52
- ghostty: 1.1.3-dev（GTK4 + libadwaita）

---

## 給 Claude Code 的提示

1. 改 C（`im-hukiime.c`）後要 `make && sudo install` + 更新 cache
2. 改 Rust 後要 `cargo build` 確認
3. 測試：先跑 `hukiimed`，再跑 `hukiime-wayland`（兩個 terminal）
4. socket: `/run/user/1000/hukiime.sock`
5. 用 `hukiime-test` 做整合測試，不需要 GUI
6. Wayland keycode = evdev code（**不要 -8**）
7. Hyprland `done` 事件無 serial 參數
8. Python replace 前先 `print('found:', old in content)` 確認
9. `sed -i 'Na\...'` 容易插入 macro 裡，用 Python 比較安全
10. `delete_surrounding_text` 對 terminal 無效，用 virtual keyboard 送 keycode

---

## Coding Guidelines

**Think Before Coding** — 不確定就問，不要自己悄悄選方案

**Simplicity First** — 只做被要求的，不加未被要求的功能

**Surgical Changes** — 只改需要改的，維持現有風格

**Goal-Driven** — 改完要 `cargo build` / `make` 驗證，多步驟先列計畫
