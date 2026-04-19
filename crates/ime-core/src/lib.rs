use cin_parser::CinTable;
use sidecar::SidecarConfig;

// ── 狀態機輸出 ────────────────────────────────────────────

#[derive(Debug, PartialEq)]
pub enum ImeOutput {
    None,
    UpdatePreedit(String),
    ShowCandidates(Vec<String>),
    Commit(String),
    Reset,
    /// 隱含選字：先 commit 第一個候選，再用這個按鍵開始新組字
    CommitAndCompose(String, Box<ImeOutput>),
}

// ── ImeEngine trait ───────────────────────────────────────

/// 所有輸入法引擎都實作這個 trait
/// Wayland 層只認識這個介面，不需要知道底下是哪種引擎
pub trait ImeEngine: Send {
    /// 處理一個按鍵，回傳 UI 應該做的事
    fn process_key(&mut self, key: char) -> ImeOutput;
    /// 目前的候選字列表
    fn candidates(&self) -> &[String];
    /// 目前的組字緩衝區
    fn buffer(&self) -> &[char];
    /// 重置所有狀態
    fn reset(&mut self);
}

// ── TableEngine：處理所有 .cin based 輸入法 ───────────────

#[derive(Debug, PartialEq)]
enum State {
    Idle,
    Composing,
    Ambiguous,
    CandidateOpen,
}

pub struct TableEngine {
    table: CinTable,
    config: SidecarConfig,
    state: State,
    buffer: Vec<char>,
    candidates: Vec<String>,
}

impl TableEngine {
    pub fn new(table: CinTable, config: SidecarConfig) -> Self {
        Self {
            table,
            config,
            state: State::Idle,
            buffer: Vec::new(),
            candidates: Vec::new(),
        }
    }

    fn handle_idle(&mut self, key: char) -> ImeOutput {
        if key == '\x1b' {
            return ImeOutput::None;
        }
        if key == '\x08' {
            return ImeOutput::Reset;
        }
        if self.is_mode_key(key) || self.table.keyname.contains_key(&key) {
            self.buffer.push(key);
            self.state = State::Composing;
            return self.evaluate();
        }
        ImeOutput::None
    }

    fn handle_composing(&mut self, key: char) -> ImeOutput {
        if key == '\x1b' {
            return self.do_reset();
        }
        if key == '\x08' {
            return self.handle_backspace();
        }
        if key == ' ' {
            return self.handle_space_in_composing();
        }
        if !self.in_extend_mode() && self.is_selkey(key) {
            return ImeOutput::None;
        }
        self.buffer.push(key);
        self.evaluate()
    }

    fn handle_space_in_composing(&mut self) -> ImeOutput {
        if self.buffer.is_empty() {
            return ImeOutput::None;
        }
        let candidates = self.lookup_candidates();
        if candidates.is_empty() {
            return self.do_reset();
        }
        self.candidates = candidates;
        self.state = State::CandidateOpen;
        ImeOutput::ShowCandidates(self.candidates.clone())
    }

    fn handle_ambiguous(&mut self, key: char) -> ImeOutput {
        if key == '\x1b' {
            return self.do_reset();
        }
        if key == '\x08' {
            return self.handle_backspace();
        }
        if key == ' ' {
            let candidates = self.lookup_candidates();
            self.candidates = candidates;
            self.state = State::CandidateOpen;
            return ImeOutput::ShowCandidates(self.candidates.clone());
        }
        self.buffer.push(key);
        self.state = State::Composing;
        self.evaluate()
    }

    fn handle_candidate_open(&mut self, key: char) -> ImeOutput {
        if key == '\x1b' {
            return self.do_reset();
        }
        if key == '\x08' {
            self.candidates.clear();
            self.state = State::Composing;
            return self.handle_backspace();
        }
        // 空白 = 選 index 0
        if key == ' ' && self.config.selection.space_is_index0 {
            return self.select_candidate(0);
        }
        // selkey 選字
        if let Some(idx) = self.selkey_index(key) {
            let actual = if self.config.selection.space_is_index0 {
                idx + 1
            } else {
                idx
            };
            return self.select_candidate(actual);
        }
        if self.table.keyname.contains_key(&key) || self.is_mode_key(key) {
            if !self.candidates.is_empty() {
                let word = self.candidates[0].clone();
                self.reset_silent();
                self.buffer.push(key);
                self.state = State::Composing;
                let next = self.evaluate();
                return ImeOutput::CommitAndCompose(word, Box::new(next));
            }
        }
        ImeOutput::None
    }

    fn evaluate(&mut self) -> ImeOutput {
        let candidates = self.lookup_candidates();
        let has_longer = self.table.trie.has_longer_prefix(&self.buffer);

        match (candidates.is_empty(), has_longer) {
            (false, true) => {
                self.state = State::Ambiguous;
                ImeOutput::UpdatePreedit(self.preedit())
            }
            (false, false) => {
                if self.config.commit.auto_commit_single && candidates.len() == 1 {
                    let word = candidates[0].clone();
                    self.reset_silent();
                    ImeOutput::Commit(word)
                } else {
                    self.candidates = candidates;
                    self.state = State::CandidateOpen;
                    ImeOutput::ShowCandidates(self.candidates.clone())
                }
            }
            (true, true) => {
                self.state = State::Composing;
                ImeOutput::UpdatePreedit(self.preedit())
            }
            (true, false) => self.do_reset(),
        }
    }

    fn lookup_candidates(&self) -> Vec<String> {
        self.table.trie.get(&self.buffer).to_vec()
    }

    fn select_candidate(&mut self, idx: usize) -> ImeOutput {
        if idx < self.candidates.len() {
            let word = self.candidates[idx].clone();
            self.reset_silent();
            ImeOutput::Commit(word)
        } else {
            ImeOutput::None
        }
    }

    fn handle_backspace(&mut self) -> ImeOutput {
        self.buffer.pop();
        if self.buffer.is_empty() {
            self.state = State::Idle;
            ImeOutput::Reset
        } else {
            self.state = State::Composing;
            self.evaluate()
        }
    }

    fn do_reset(&mut self) -> ImeOutput {
        self.reset_silent();
        ImeOutput::Reset
    }

    fn reset_silent(&mut self) {
        self.buffer.clear();
        self.candidates.clear();
        self.state = State::Idle;
    }

    fn is_mode_key(&self, key: char) -> bool {
        self.config.mode.mode_key == Some(key)
    }

    fn in_extend_mode(&self) -> bool {
        self.config
            .mode
            .mode_key
            .map(|mk| self.buffer.first() == Some(&mk))
            .unwrap_or(false)
    }

    fn is_selkey(&self, key: char) -> bool {
        self.config.selection.selkeys.contains(&key)
    }

    fn selkey_index(&self, key: char) -> Option<usize> {
        self.config.selection.selkeys.iter().position(|&k| k == key)
    }

    fn preedit(&self) -> String {
        self.buffer
            .iter()
            .map(|ch| match self.table.keyname.get(ch) {
                Some(name) => name.clone(),
                None => ch.to_string(),
            })
            .collect::<Vec<_>>()
            .join("")
    }
}

impl ImeEngine for TableEngine {
    fn process_key(&mut self, key: char) -> ImeOutput {
        match self.state {
            State::Idle => self.handle_idle(key),
            State::Composing => self.handle_composing(key),
            State::Ambiguous => self.handle_ambiguous(key),
            State::CandidateOpen => self.handle_candidate_open(key),
        }
    }

    fn candidates(&self) -> &[String] {
        &self.candidates
    }

    fn buffer(&self) -> &[char] {
        &self.buffer
    }

    fn reset(&mut self) {
        self.reset_silent();
    }
}

// ── 測試 ─────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use cin_parser::parse as parse_cin;
    use sidecar::parse as parse_sidecar;

    fn make_engine() -> TableEngine {
        let cin = include_str!("../tests/data/dayi3.cin");
        let toml = include_str!("../tests/data/dayi3.toml");
        let table = parse_cin(cin).unwrap();
        let config = parse_sidecar(toml).unwrap();
        TableEngine::new(table, config)
    }

    #[test]
    fn test_extend_mode_enter() {
        let mut e = make_engine();
        let out = e.process_key('=');
        assert_eq!(out, ImeOutput::UpdatePreedit("區".to_string()));
    }

    #[test]
    fn test_eq_apostrophe_ambiguous() {
        let mut e = make_engine();
        e.process_key('=');
        let out = e.process_key('\'');
        assert!(matches!(out, ImeOutput::UpdatePreedit(_)));
    }

    #[test]
    fn test_eq_apostrophe_space_shows_candidates() {
        let mut e = make_engine();
        e.process_key('=');
        e.process_key('\'');
        let out = e.process_key(' ');
        assert_eq!(out, ImeOutput::ShowCandidates(vec!["′".to_string()]));
    }

    #[test]
    fn test_eq_apostrophe_space_space_commits() {
        let mut e = make_engine();
        e.process_key('=');
        e.process_key('\'');
        e.process_key(' ');
        let out = e.process_key(' ');
        assert_eq!(out, ImeOutput::Commit("′".to_string()));
    }

    #[test]
    fn test_eq_apostrophe_apostrophe_commits() {
        let mut e = make_engine();
        e.process_key('=');
        e.process_key('\'');
        let out = e.process_key('\'');
        assert_eq!(out, ImeOutput::Commit("\u{201D}".to_string()));
    }

    #[test]
    fn test_esc_resets() {
        let mut e = make_engine();
        e.process_key('=');
        e.process_key('\'');
        let out = e.process_key('\x1b');
        assert_eq!(out, ImeOutput::Reset);
        assert!(e.buffer().is_empty());
    }

    #[test]
    fn test_backspace() {
        let mut e = make_engine();
        e.process_key('=');
        e.process_key('a');
        let out = e.process_key('\x08');
        assert!(matches!(out, ImeOutput::UpdatePreedit(_)));
        assert_eq!(e.buffer(), &['=']);
    }

    /// trait object 測試：確認可以透過 &mut dyn ImeEngine 使用
    #[test]
    fn test_trait_object() {
        let mut e = make_engine();
        let engine: &mut dyn ImeEngine = &mut e;
        engine.process_key('=');
        engine.process_key('a');
        assert_eq!(engine.buffer(), &['=', 'a']);
        engine.reset();
        assert!(engine.buffer().is_empty());
    }
}
