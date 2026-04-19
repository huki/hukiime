hukiime 候選字視窗實驗紀錄（第一階段：純 Log 成功）
日期：2026-04-19
狀態：✅ 第一階段成功（資料正確接收並顯示 selkey + 候選字）
實驗目標
讓 hukiime-wayland 正確接收 ServerMessage::ShowCandidates，並以大易三碼習慣的格式顯示候選字：

第 0 個候選字 → ␣（空白鍵）
第 1~9 個 → 對應 selkeys (' [ ] - \ " { } _)

已完成修改（最小外科手術式）
1. Cargo.toml（crates/hukiime-wayland/Cargo.toml）

已移除 smithay-client-toolkit 和 cairo-rs（暫時不引入複雜依賴）

2. crates/hukiime-wayland/src/lib.rs 修改重點
(A) 新增 CandidateWindow（完整程式碼）
Rust// === 候選字視窗（純 log 實驗版 - 大易三碼正確版）===
pub(crate) struct CandidateWindow {
    current_candidates: Vec<String>,
    visible: bool,
}

impl CandidateWindow {
    fn new() -> Self {
        Self {
            current_candidates: vec![],
            visible: false,
        }
    }

    // 大易三碼正確顯示順序
    const SELKEYS: [&'static str; 9] = ["'", "[", "]", "-", "\\", "\"", "{", "}", "_"];

    fn show(&mut self, candidates: Vec<String>) {
        self.current_candidates = candidates;
        self.visible = true;
        self.redraw();
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn redraw(&self) {
        if !self.visible || self.current_candidates.is_empty() {
            return;
        }

        let mut text = String::new();

        for (i, cand) in self.current_candidates.iter().take(10).enumerate() {
            if i > 0 {
                text.push(' ');
            }

            if i == 0 {
                text.push_str("␣");        // 第 0 個用空白鍵表示
            } else if let Some(sel) = Self::SELKEYS.get(i - 1) {
                text.push_str(sel);
            } else {
                text.push_str(" ");
            }

            text.push_str(cand);
        }

        eprintln!("=== 候選字視窗（大易三碼正確版） ===\n{}\n===================", text);
    }
}
(B) ImeState struct 新增欄位
Rust// === 新增：候選字視窗 ===
    pub candidate_window: CandidateWindow,
(C) ImeState::new() 初始化
Rustcandidate_window: CandidateWindow::new(),
(D) response handling 修改（run() 函數內）
RustServerMessage::ShowCandidates { candidates } => {
                            if !candidates.is_empty() {
                                state.candidate_window.show(candidates);
                            } else {
                                state.candidate_window.hide();
                            }
                        }
並在 ServerMessage::Commit 和 ServerMessage::Reset 的 im.commit(state.serial); 之後各加上：
Ruststate.candidate_window.hide();
驗證結果（你實際看到的 log）

成功顯示：␣像 '㑰
空白鍵對應第 0 個候選字
selkey 順序正確
Commit / Reset 時視窗隱藏（不再持續印 log）
原有輸入法功能（Commit、Preedit、鍵轉發）不受影響

目前限制（下一階段待解決）

目前只在 terminal 印 log，使用者還看不到視覺視窗
selkeys 是寫死在程式碼中（尚未從 dayi3.toml 讀取）
視窗位置固定（尚未實作 popup）

下一步實驗方向（可選）

第二階段：實作真 xdg_popup + Cairo 繪圖（固定位置顯示半透明視窗）
讓 selkeys 從 sidecar 動態傳過 socket
支援 cursor rectangle（視窗跟隨輸入游標）
處理超過 10 個候選字的翻頁


建議：

把上面檔案存成 docs/hukiime-candidate-window-experiment.md 或直接加到你的 CLAUDE.md 中。
如果你想繼續做第二階段（真視窗），請告訴我：「開始第二階段」，我會給你加入 smithay-client-toolkit + cairo-rs 的乾淨 patch。

現在實驗第一階段已經完全正常，你可以放心繼續往下做。
有什麼想調整的（例如把 ␣ 改成 Space、或想直接跳第二階段），直接告訴我即可！
恭喜你，這一步走得很穩。
