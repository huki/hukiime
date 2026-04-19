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
│   │       ├── hukiimed.rs      # 主 daemon（socket server）
│   │       └── hukiime-wayland.rs  # Wayland IME adapter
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
App（GTK3）                App（foot/GTK4）
    ↓ GTK_IM_MODULE=hukiime     ↓ zwp_text_input_v3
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
- `DeleteSurrounding { offset, nchars }` — 刪除周圍文字
- `Reset` — 清空組字區
- `None` — 什麼都不做

---

## 關鍵設計決策

### .cin 格式

- 純文字，UTF-8 強制
- 三個區塊：`%keyname`（字根顯示）、`%chardef`（按鍵→候選字）
- 使用 Trie 結構儲存 chardef，支援 prefix lookup
- 同一碼可對應多個候選字（按出現順序排列）

### Sidecar（dayi3.toml）

```toml
[mode]
mode_key = "="          # = 鍵進入擴充模式

[selection]
selkeys = ["'", "[", "]", "-", "\\", "\"", "{", "}", "_"]
space_is_index0 = true  # 空白 = index 0，' = index 1

[commit]
auto_commit_single = true   # 唯一候選直接送出
auto_full_up = true

[switching]
style = "standalone"    # standalone = 輸入法自管切換，framework = 外部框架管
toggle_key = "shift"    # Shift 切換中英文
default_chinese = true
```

### 大易三碼特殊行為

1. **擴充模式**：`=` 鍵進入，selkey 停止攔截
2. **歧義處理**：有候選字 AND 有更長前綴 → 等待，空白確認碼序
3. **隱含選字**：候選窗開啟時，按有效字根鍵 → 自動選第一個候選，該鍵成為下一個字的第一碼
4. **selkey 與字根衝突**：`'` 同時是 selkey(index 1) 和字根(號)，selkey 優先

### ImeEngine 狀態機

```
Idle → Composing（按字根鍵）
Composing → Ambiguous（有候選且有更長前綴）
Composing → CandidateOpen（有候選且無更長前綴）
Ambiguous → CandidateOpen（按空白確認）
CandidateOpen → Idle（選字送出）
任何狀態 → Idle（ESC）
```

### Wayland 注意事項

- **Keycode**：`zwp_input_method_keyboard_grab_v2` 給的是 evdev code（不是 X11 keycode！）
  - X11 keycode = evdev + 8，`wev` 顯示的是 X11 keycode
  - hukiime-wayland 直接用 evdev code 做 mapping
- **Done 事件**：Hyprland 版本的 `input-method-unstable-v2.xml` 的 `done` 事件**沒有 serial 參數**（跟標準版不同）
- **Grab 時機**：在 `Done` 事件裡建立 keyboard grab，不在 `Activate` 裡
- **不能阻塞 event loop**：socket 通訊放在 pending queue，在 `blocking_dispatch` 返回後才處理
- **Protocol XML**：使用 Hyprland 的版本 `/home/huki/Debian-Hyprland/build/src/Hyprland/protocols/input-method-unstable-v2.xml`

---

## 執行方式

```bash
# Terminal 1：啟動主 daemon
cd ~/Projects/hukiime
cargo run -p hukiime-cli --bin hukiimed -- \
  crates/cin-parser/tests/data/dayi3.cin \
  crates/sidecar/tests/data/dayi3.toml

# Terminal 2：啟動 Wayland adapter（for foot/GTK4）
cargo run -p hukiime-cli --bin hukiime-wayland

# GTK3 app 使用 hukiime
GTK_IM_MODULE=hukiime <app>

# 安裝 GTK3 module
cd crates/gtk-immodule
make && sudo install -m 755 im-hukiime.so \
  /usr/lib/x86_64-linux-gnu/gtk-3.0/3.0.0/immodules/
sudo /usr/lib/x86_64-linux-gnu/libgtk-3-0/gtk-query-immodules-3.0 --update-cache
```

---

## 待辦事項

### 短期（影響日常使用）
- [ ] 候選字視窗（目前看不到候選字，全靠盲打）
- [x] Backspace buffer 空時往前刪字（`ime-core` `handle_idle` 回傳 `ImeOutput::Reset`）
- [x] Wayland 未映射按鍵轉發（`zwp_virtual_keyboard_v1`，方向鍵/Tab/Home/End 不再被吞）
- [ ] Delete 鍵支援
- [ ] 方向鍵在中文模式有 buffer 時 reset 組字區（目前：直接轉發，buffer 殘留）
- [ ] ghostty（GTK4）支援
- [ ] Edge 支援（`GTK_IM_MODULE=hukiime microsoft-edge`）
- [ ] systemd user service 自動啟動

### 中期
- [ ] 翻頁功能（候選字超過 10 個）
- [ ] Qt IM module
- [ ] 使用者詞庫
- [ ] xkbcommon 整合（正確處理鍵盤佈局）

### 長期
- [ ] 酷音（注音）整合 → 實作 `ChewingEngine: ImeEngine`
- [ ] Windows TSF adapter
- [ ] macOS IMKit adapter
- [ ] iOS/Android

---

## 已知問題

1. **GTK3 im-hukiime.so**：每次按鍵都需要穩定連線，socket 斷線會造成狀態不同步
2. **候選字視窗**：目前 `ShowCandidates` 訊息被忽略，使用者看不到候選字
3. **Delete 鍵**：GTK3 的 `gtk_im_context_delete_surrounding(ctx, 0, 1)` 行為待驗證
4. **Wayland serial**：`im.commit(serial)` 用 `state.serial`（Done 事件的 serial），不是 key event 的 serial

---

## 環境資訊

- OS: Debian GNU/Linux forky/sid
- WM: Hyprland 0.54.3（Wayland）
- Rust: 1.93.1
- GTK3: 3.24.52
- wayland-client: 0.31
- wayland-protocols: 0.32

---

## 給 Claude Code 的提示

1. 修改 C 程式（`im-hukiime.c`）後要 `make && sudo install` 並更新 cache
2. 修改 Rust 後要 `cargo build` 確認編譯成功
3. 測試時先跑 `hukiimed`，再跑 `hukiime-wayland` 或 GTK3 app
4. socket path: `/run/user/1000/hukiime.sock`
5. 用 `hukiime-test` crate 做 socket 層的整合測試，不需要開 GUI
6. Wayland keycode = evdev code（不要 -8）
7. Hyprland 的 `done` 事件沒有 serial 參數
# CLAUDE.md

Behavioral guidelines to reduce common LLM coding mistakes. Merge with project-specific instructions as needed.

**Tradeoff:** These guidelines bias toward caution over speed. For trivial tasks, use judgment.

## 1. Think Before Coding

**Don't assume. Don't hide confusion. Surface tradeoffs.**

Before implementing:
- State your assumptions explicitly. If uncertain, ask.
- If multiple interpretations exist, present them - don't pick silently.
- If a simpler approach exists, say so. Push back when warranted.
- If something is unclear, stop. Name what's confusing. Ask.

## 2. Simplicity First

**Minimum code that solves the problem. Nothing speculative.**

- No features beyond what was asked.
- No abstractions for single-use code.
- No "flexibility" or "configurability" that wasn't requested.
- No error handling for impossible scenarios.
- If you write 200 lines and it could be 50, rewrite it.

Ask yourself: "Would a senior engineer say this is overcomplicated?" If yes, simplify.

## 3. Surgical Changes

**Touch only what you must. Clean up only your own mess.**

When editing existing code:
- Don't "improve" adjacent code, comments, or formatting.
- Don't refactor things that aren't broken.
- Match existing style, even if you'd do it differently.
- If you notice unrelated dead code, mention it - don't delete it.

When your changes create orphans:
- Remove imports/variables/functions that YOUR changes made unused.
- Don't remove pre-existing dead code unless asked.

The test: Every changed line should trace directly to the user's request.

## 4. Goal-Driven Execution

**Define success criteria. Loop until verified.**

Transform tasks into verifiable goals:
- "Add validation" → "Write tests for invalid inputs, then make them pass"
- "Fix the bug" → "Write a test that reproduces it, then make it pass"
- "Refactor X" → "Ensure tests pass before and after"

For multi-step tasks, state a brief plan:
```
1. [Step] → verify: [check]
2. [Step] → verify: [check]
3. [Step] → verify: [check]
```

Strong success criteria let you loop independently. Weak criteria ("make it work") require constant clarification.

---

**These guidelines are working if:** fewer unnecessary changes in diffs, fewer rewrites due to overcomplication, and clarifying questions come before implementation rather than after mistakes.
