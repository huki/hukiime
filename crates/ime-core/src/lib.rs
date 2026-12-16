use cin_parser::CinTable;
use sidecar::SidecarConfig;
use std::sync::Arc;

#[cfg(test)]
mod properties;

// ── State machine output ──────────────────────────────────────

#[derive(Debug, PartialEq)]
pub enum ImeOutput {
    None,
    UpdatePreedit(String),
    ShowCandidates(Vec<String>),
    Commit(String),
    Reset,
    /// Implicit selection: commit the first candidate, then begin composing with this key
    CommitAndCompose(String, Box<ImeOutput>),
}

// ── ImeEngine trait ───────────────────────────────────────────

/// All IME engines implement this trait.
/// The Wayland layer only knows this interface and does not care about the underlying engine.
pub trait ImeEngine: Send + Sync {
    /// Process one key press and return what the UI should do
    fn process_key(&mut self, key: char) -> ImeOutput;
    fn candidates(&self) -> &[String];
    fn buffer(&self) -> &[char];
    /// Buffer formatted as human-readable preedit text (keynames where available)
    fn preedit(&self) -> String;
    fn reset(&mut self);
    fn selkeys(&self) -> &[char];
    fn space_is_index0(&self) -> bool;
    /// Whether this key would extend the current buffer into a valid entry
    /// prefix (both Composing and Ambiguous). Pagination-aware adapters
    /// (daemon page>0 interception, Android candidate strip) consult this
    /// BEFORE treating the key as a candidate-selection pick — extension must
    /// win over selection in every state (B4/B25 parity, B26/B27).
    fn can_extend(&self, key: char) -> bool;
    /// Clone this engine into a fresh owned instance (B20: per-connection state).
    /// A newly-cloned engine starts in the Idle state (empty buffer) so each
    /// client connection gets its own independent composition.
    fn clone_box(&self) -> Box<dyn ImeEngine>;
}

// ── TableEngine: handles all .cin-based input methods ────────

#[derive(Debug, PartialEq)]
enum State {
    Idle,
    Composing,
    Ambiguous,
    CandidateOpen,
}

pub struct TableEngine {
    /// Shared by `Arc`: per-connection engines (`clone_box`, B20) clone the
    /// definition in O(1) instead of deep-copying the whole trie.
    table: Arc<CinTable>,
    config: Arc<SidecarConfig>,
    state: State,
    buffer: Vec<char>,
    candidates: Vec<String>,
}

impl TableEngine {
    pub fn new(table: CinTable, config: SidecarConfig) -> Self {
        Self {
            table: Arc::new(table),
            config: Arc::new(config),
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
        if key == '\n' {
            // Enter: commit raw key sequence as ASCII (fcitx5-compatible behavior)
            let raw: String = self.buffer.iter().collect();
            self.reset_silent();
            return ImeOutput::Commit(raw);
        }
        if key == '\x7f' {
            return ImeOutput::None; // Delete: absorb (buffer has no cursor concept)
        }
        if key == ' ' {
            return self.handle_space_in_composing();
        }
        // No mode-key branch here (B44, added 2026-11-30, reverted the same
        // day by user decision): `=` is a plain root key, so a dead prefix +
        // `=` (`m4=`) falls through to the buffer push below; `evaluate()`
        // finds no entry and no longer prefix → `do_reset()`. Buffer and key
        // are both discarded and nothing is committed — the same treatment as
        // any dead root key in the dead-buffer matrix (AGENTS.md 8.33).
        if self.is_selkey(key) {
            // Selkey/root conflict: if this key starts a valid longer entry,
            // let it form a longer key name (e.g. Dayi's ' = selkey AND 號
            // root); otherwise swallow it (no candidates yet, and a longer
            // prefix through this key does not exist).
            let mut extended = self.buffer.clone();
            extended.push(key);
            if self.table.trie.is_valid_prefix(&extended) {
                self.buffer.push(key);
                return self.evaluate();
            }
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
        if key == '\n' {
            let raw: String = self.buffer.iter().collect();
            self.reset_silent();
            return ImeOutput::Commit(raw);
        }
        if key == '\x7f' {
            return ImeOutput::None;
        }
        if key == ' ' {
            // space_is_index0: space selects index 0 (same as CandidateOpen)
            if self.config.selection.space_is_index0 && !self.candidates.is_empty() {
                return self.select_candidate(0);
            }
            // Without space_is_index0: confirm current prefix and open candidate window
            if self.config.commit.auto_commit_single && self.candidates.len() == 1 {
                let word = self.candidates[0].clone();
                self.reset_silent();
                return ImeOutput::Commit(word);
            }
            self.state = State::CandidateOpen;
            return ImeOutput::ShowCandidates(self.candidates.clone());
        }
        // B29: a mode key (Dayi's `=`) is a root that opens an extended word
        // (`=1`, `=a`, `=-`, …), never a continuation of the current word. It
        // is not a selkey, so it reaches here after the space/enter checks.
        // Implicit-select the first candidate and begin composing with it —
        // parity with handle_candidate_open (old bug: `=` was pushed onto the
        // buffer, `x=` was invalid → do_reset() swallowed the key).
        // Guard `!can_extend(key)`: when the mode key is itself a valid
        // continuation of the buffer (e.g. `=` → `==` → `===`), it is a
        // normal extension, not a new word — fall through to buffer-push.
        // Kept by user decision (2026-11-30): the candidate window is already
        // open here, like CandidateOpen. In Composing (no candidates) the
        // mode key gets no such branch — a dead prefix there Resets (B44
        // reverted).
        if self.is_mode_key(key) && !self.candidates.is_empty() && !self.can_extend(key) {
            let word = self.candidates[0].clone();
            self.reset_silent();
            self.buffer.push(key);
            self.state = State::Composing;
            let next = self.evaluate();
            return ImeOutput::CommitAndCompose(word, Box::new(next));
        }
        // B25: extension-first, parity with B4 (Composing). A selkey that
        // continues a valid longer entry must extend the buffer — Dayi's `-`
        // is selkey index 3 AND the root of `=--`, so `=--` must be typable
        // from an Ambiguous `=-`. Only when no extension exists does the
        // selkey select an in-range candidate; otherwise it is swallowed and
        // the buffer is preserved (never Reset).
        if let Some(idx) = self.selkey_index(key) {
            let mut extended = self.buffer.clone();
            extended.push(key);
            if self.table.trie.is_valid_prefix(&extended) {
                self.buffer.push(key);
                return self.evaluate();
            }
            let actual = self.config.selection.abs_index(idx);
            if actual < self.candidates.len() {
                return self.select_candidate(actual);
            }
            return ImeOutput::None;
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
        if key == '\n' {
            let raw: String = self.buffer.iter().collect();
            self.reset_silent();
            return ImeOutput::Commit(raw);
        }
        if key == '\x7f' {
            return ImeOutput::None;
        }
        // Space = select index 0
        if key == ' ' && self.config.selection.space_is_index0 {
            return self.select_candidate(0);
        }
        // Selection key
        if let Some(idx) = self.selkey_index(key) {
            return self.select_candidate(self.config.selection.abs_index(idx));
        }
        if (self.table.keyname.contains_key(&key) || self.is_mode_key(key))
            && !self.candidates.is_empty()
        {
            let word = self.candidates[0].clone();
            self.reset_silent();
            self.buffer.push(key);
            self.state = State::Composing;
            let next = self.evaluate();
            return ImeOutput::CommitAndCompose(word, Box::new(next));
        }
        ImeOutput::None
    }

    fn evaluate(&mut self) -> ImeOutput {
        let candidates = self.lookup_candidates();
        let has_longer = self.table.trie.has_longer_prefix(&self.buffer);

        match (candidates.is_empty(), has_longer) {
            (false, true) => {
                // Has candidates AND can still be extended: show candidates immediately.
                // Do NOT auto_commit_single here — user might want the longer sequence.
                self.candidates = candidates;
                self.state = State::Ambiguous;
                ImeOutput::ShowCandidates(self.candidates.clone())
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
                // B45: this buffer has no candidates, so the engine must not keep
                // the previous (shorter) buffer's list. `candidates()` is a public
                // view of the visible list — Android reads it directly to decide
                // selkey interception — so a stale list here commits a wrong
                // character. The invariant is candidates() == trie.get(buffer()).
                self.candidates.clear();
                self.state = State::Composing;
                ImeOutput::UpdatePreedit(self.format_preedit())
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
            self.candidates.clear();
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

    fn is_selkey(&self, key: char) -> bool {
        self.config.selection.selkeys.contains(&key)
    }

    fn selkey_index(&self, key: char) -> Option<usize> {
        self.config.selection.selkeys.iter().position(|&k| k == key)
    }

    fn format_preedit(&self) -> String {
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
    fn clone_box(&self) -> Box<dyn ImeEngine> {
        // Clone from the underlying table/config rather than the whole engine:
        // the resulting engine is guaranteed to start in the Idle state so each
        // per-client connection owns an independent composition (B20).
        // Arc clones make this O(1) — no trie deep copy per connection.
        Box::new(Self {
            table: Arc::clone(&self.table),
            config: Arc::clone(&self.config),
            state: State::Idle,
            buffer: Vec::new(),
            candidates: Vec::new(),
        })
    }

    fn process_key(&mut self, key: char) -> ImeOutput {
        // The adapter sends '\x00' as a solo-modifier tap sentinel (Shift mode toggle).
        // It must be absorbed in every state, never pushed into the buffer (B8) —
        // previously it leaked as NUL garbage into the buffer in Framework style.
        if key == '\x00' {
            return ImeOutput::None;
        }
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

    fn preedit(&self) -> String {
        self.format_preedit()
    }

    fn selkeys(&self) -> &[char] {
        &self.config.selection.selkeys
    }

    fn space_is_index0(&self) -> bool {
        self.config.selection.space_is_index0
    }

    fn can_extend(&self, key: char) -> bool {
        let mut extended = self.buffer().to_vec();
        extended.push(key);
        self.table.trie.is_valid_prefix(&extended)
    }

    fn reset(&mut self) {
        self.reset_silent();
    }
}

// ── Tests ─────────────────────────────────────────────────────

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
        // '=' has candidate "區" AND longer sequences exist → Ambiguous, shows candidate immediately
        let mut e = make_engine();
        let out = e.process_key('=');
        assert_eq!(out, ImeOutput::ShowCandidates(vec!["區".to_string()]));
    }

    #[test]
    fn test_eq_apostrophe_shows_candidates_immediately() {
        // Ambiguous state now shows candidates immediately without needing space
        let mut e = make_engine();
        e.process_key('=');
        let out = e.process_key('\'');
        assert_eq!(out, ImeOutput::ShowCandidates(vec!["′".to_string()]));
    }

    #[test]
    fn test_eq_apostrophe_space_commits_first() {
        // Space selects index 0 (space_is_index0 = true)
        let mut e = make_engine();
        e.process_key('=');
        e.process_key('\'');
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
        // After backspace, '=' alone is still Ambiguous (has candidate "區" + longer sequences)
        let mut e = make_engine();
        e.process_key('=');
        e.process_key('a');
        let out = e.process_key('\x08');
        assert!(matches!(out, ImeOutput::ShowCandidates(_)));
        assert_eq!(e.buffer(), &['=']);
    }

    // ── Enter behavior tests ──────────────────────────────────────────
    // Enter with a buffer commits the raw key sequence as ASCII (fcitx5-compatible).
    // Enter without a buffer is forwarded by the adapter layer, not sent to the daemon.

    #[test]
    fn test_enter_in_composing_commits_raw_buffer() {
        let mut e = make_engine();
        e.process_key('=');
        e.process_key('a');
        let out = e.process_key('\n');
        assert_eq!(out, ImeOutput::Commit("=a".to_string()));
        assert!(e.buffer().is_empty());
    }

    #[test]
    fn test_enter_in_ambiguous_commits_raw_buffer() {
        let mut e = make_engine();
        e.process_key('=');
        let out_ambiguous = e.process_key('\'');
        assert!(matches!(out_ambiguous, ImeOutput::ShowCandidates(_)), "should show candidates in Ambiguous");
        let out = e.process_key('\n');
        assert_eq!(out, ImeOutput::Commit("='".to_string()));
        assert!(e.buffer().is_empty());
    }

    #[test]
    fn test_enter_in_candidate_open_commits_raw_buffer() {
        // ;;; has multiple candidates and no longer prefix → reaches CandidateOpen directly
        let mut e = make_engine();
        e.process_key(';');
        e.process_key(';');
        let cand_open = e.process_key(';');
        assert!(matches!(cand_open, ImeOutput::ShowCandidates(_)), ";;; should be CandidateOpen");
        let out = e.process_key('\n');
        assert_eq!(out, ImeOutput::Commit(";;;".to_string()));
        assert!(e.buffer().is_empty());
    }

    #[test]
    fn test_enter_in_idle_is_none() {
        // In Idle (no buffer), Enter returns None; the adapter forwards it directly.
        let mut e = make_engine();
        let out = e.process_key('\n');
        assert_eq!(out, ImeOutput::None);
    }

    // ── Delete behavior tests ─────────────────────────────────────────
    // Delete with a buffer is absorbed (buffer has no cursor).
    // Delete without a buffer is forwarded by the adapter layer.

    #[test]
    fn test_delete_in_composing_is_absorbed() {
        let mut e = make_engine();
        e.process_key('=');
        e.process_key('a');
        let buf_before: Vec<char> = e.buffer().to_vec();
        let out = e.process_key('\x7f');
        assert_eq!(out, ImeOutput::None);
        assert_eq!(e.buffer(), buf_before.as_slice(), "buffer should not change");
    }

    #[test]
    fn test_delete_in_ambiguous_is_absorbed() {
        let mut e = make_engine();
        e.process_key('=');
        e.process_key('\'');
        let buf_before: Vec<char> = e.buffer().to_vec();
        let out = e.process_key('\x7f');
        assert_eq!(out, ImeOutput::None);
        assert_eq!(e.buffer(), buf_before.as_slice());
    }

    #[test]
    fn test_delete_in_candidate_open_is_absorbed() {
        let mut e = make_engine();
        e.process_key('=');
        e.process_key('\'');
        e.process_key(' ');
        let buf_before: Vec<char> = e.buffer().to_vec();
        let out = e.process_key('\x7f');
        assert_eq!(out, ImeOutput::None);
        assert_eq!(e.buffer(), buf_before.as_slice());
    }

    /// Trait object test: verify the engine can be used via &mut dyn ImeEngine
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

    /// B4: in Composing (no candidates yet, but a longer prefix exists), a
    /// selkey that continues a valid prefix must extend the buffer instead
    /// of being swallowed ("a": structural prefix → "a'" commits 丁).
    #[test]
    fn test_composing_selkey_root_conflict_extends() {
        let cin = r#"%ename conflict
%cname Conflict
%selkey '[]-\"{}_
%keyname begin
a 甲
%keyname end
%chardef begin
a' 丁
b 乙
%chardef end
"#;
        let toml = include_str!("../tests/data/dayi3.toml");
        let table = parse_cin(cin).unwrap();
        let config = parse_sidecar(toml).unwrap();
        let mut e = TableEngine::new(table, config);

        // "a" → no candidates, has longer prefix → Composing
        let out_a = e.process_key('a');
        assert!(matches!(out_a, ImeOutput::UpdatePreedit(_)),
                "'a' should be Composing, got {:?}", out_a);

        // "'" is a selkey AND a valid continuation → must extend, not swallow.
        // Old code absorbed it (ImeOutput::None); fix pushes it and commits 丁.
        let out = e.process_key('\'');
        assert!(matches!(out, ImeOutput::Commit(ref t) if t == "丁"),
                "pressing ' after a should extend and commit 丁, got {:?}", out);
    }

    /// B4 companion: a selkey with no valid continuation in Composing is
    /// swallowed (ImeOutput::None), and the buffer stays untouched.
    #[test]
    fn test_composing_selkey_without_extension_swallowed() {
        let cin = r#"%ename conflict2
%cname Conflict2
%selkey '[]-\"{}_
%keyname begin
a 甲
%keyname end
%chardef begin
ab 丁
%chardef end
"#;
        let toml = include_str!("../tests/data/dayi3.toml");
        let table = parse_cin(cin).unwrap();
        let config = parse_sidecar(toml).unwrap();
        let mut e = TableEngine::new(table, config);

        // "a" → no candidates, has longer prefix "ab" → Composing
        let out_a = e.process_key('a');
        assert!(matches!(out_a, ImeOutput::UpdatePreedit(_)),
                "'a' should be Composing, got {:?}", out_a);

        // "'" is not the start of any longer entry → swallow, buffer unchanged
        let out = e.process_key('\'');
        assert_eq!(out, ImeOutput::None, "unextendable selkey must be swallowed");
        assert_eq!(e.buffer(), &['a'], "buffer must stay 'a'");
    }

    /// B24: in extend mode (buffer led by mode_key `=`), a selkey must select
    /// its candidate in an Ambiguous state instead of being swallowed and
    /// clearing the buffer (old bug: `=1` then `'` → Reset, user saw the
    /// buffer vanish). The table mirrors dayi3: `=x` has multiple candidates
    /// AND a longer entry `=xy` exists, so `=x` is Ambiguous.
    #[test]
    fn test_extend_mode_ambiguous_selkey_selects() {
        let cin = r#"%ename b24
%cname B24
%selkey '[]-\"{}_
%keyname begin
x 甲
%keyname end
%chardef begin
=x 一
=x 乙
=xy 丙
%chardef end
"#;
        let toml = include_str!("../tests/data/dayi3.toml"); // mode_key = "="
        let table = parse_cin(cin).unwrap();
        let config = parse_sidecar(toml).unwrap();
        let mut e = TableEngine::new(table, config);

        // '=' → no exact entry, longer exists → Composing
        let out_eq = e.process_key('=');
        assert!(matches!(out_eq, ImeOutput::UpdatePreedit(_)),
                "'=' should be Composing, got {:?}", out_eq);
        // 'x' → "=x" has 2 candidates AND longer "=xy" → Ambiguous
        let out_x = e.process_key('x');
        assert!(matches!(out_x, ImeOutput::ShowCandidates(_)),
                "'x' should be Ambiguous (show candidates), got {:?}", out_x);
        // selkey ' → abs_index 1 → "乙" (previously: Reset, buffer cleared)
        let out = e.process_key('\'');
        assert!(matches!(out, ImeOutput::Commit(ref t) if t == "乙"),
                "'=' + 'x' + ' should commit 乙, got {:?}", out);
    }

    /// B24 companion: an out-of-range selkey in an Ambiguous extend-mode state
    /// (index beyond the candidate count) must be swallowed — keep the buffer,
    /// never Reset (old bug cleared the buffer here too).
    #[test]
    fn test_extend_mode_out_of_range_selkey_swallowed() {
        let cin = r#"%ename b24b
%cname B24b
%selkey '[]-\"{}_
%keyname begin
x 甲
%keyname end
%chardef begin
=x 一
=x 乙
=xy 丙
%chardef end
"#;
        let toml = include_str!("../tests/data/dayi3.toml");
        let table = parse_cin(cin).unwrap();
        let config = parse_sidecar(toml).unwrap();
        let mut e = TableEngine::new(table, config);
        e.process_key('=');
        e.process_key('x'); // Ambiguous, 2 candidates
        // '{' = selkey index 7 → abs_index 8 > 2 candidates, and "=x{" is not a
        //  valid prefix → swallow, buffer preserved (not Reset).
        let out = e.process_key('{');
        assert_eq!(out, ImeOutput::None, "out-of-range selkey must be swallowed");
        assert_eq!(e.buffer(), &['=', 'x'], "buffer must be preserved");
    }

    /// B25: in an Ambiguous extend-mode state (buffer `=-`), a selkey that
    /// continues a valid longer entry must EXTEND the buffer instead of
    /// selecting a candidate. Dayi's `-` is selkey index 3 AND the root of
    /// `=--`, so `=-` then `-` must advance to `=--` and show its candidates.
    /// (Old bug: selection-first committed `=-`'s slot-4 candidate `│`.)
    #[test]
    fn test_extend_mode_ambiguous_selkey_extends() {
        let cin = r#"%ename b25
%cname B25
%selkey '[]-\"{}_
%keyname begin
x 甲
%keyname end
%chardef begin
= 區
=- ─
=- └
=- ┴
=- ┘
=- ├
=- │
=- ┤
=- ┐
=-- ˍ
=-- ＿
%chardef end
"#;
        let toml = include_str!("../tests/data/dayi3.toml"); // space_is_index0, mode_key = "="
        let table = parse_cin(cin).unwrap();
        let config = parse_sidecar(toml).unwrap();
        let mut e = TableEngine::new(table, config);

        // '=' → only candidate "區", no longer prefix → auto_commit_single
        // would commit, so use a buffer that lands in Ambiguous: `=-` has
        // candidates AND a longer entry `=--`.
        e.process_key('=');
        e.process_key('-'); // `=-` → candidates + `=--` exists → Ambiguous
        assert!(!e.candidates().is_empty(), "'=-' must be Ambiguous with candidates");

        // '-' is selkey index 3 → abs_index 4, in range of `=-`'s candidates.
        // But `=--` is a valid extension → must EXTEND, not select (B25).
        let out = e.process_key('-');
        assert!(
            matches!(out, ImeOutput::ShowCandidates(_))
                && e.buffer() == &['=', '-', '-'],
            "pressing '-' after '=-' must extend to '=--' and show its candidates, got {:?}, buffer {:?}",
            out, e.buffer()
        );
    }

    /// B25 companion: in the same Ambiguous extend-mode state (buffer `=-`),
    /// a selkey that does NOT continue a valid entry must still SELECT its
    /// in-range candidate (selection must keep working, B4 must not regress).
    #[test]
    fn test_extend_mode_ambiguous_selkey_without_extension_selects() {
        let cin = r#"%ename b25b
%cname B25b
%selkey '[]-\"{}_
%keyname begin
x 甲
%keyname end
%chardef begin
= 區
=- ─
=- └
=- ┴
=- ┘
=- ├
=- │
=- ┤
=- ┐
=-- ˍ
=-- ＿
%chardef end
"#;
        let toml = include_str!("../tests/data/dayi3.toml");
        let table = parse_cin(cin).unwrap();
        let config = parse_sidecar(toml).unwrap();
        let mut e = TableEngine::new(table, config);

        e.process_key('=');
        e.process_key('-'); // `=-` → Ambiguous
        // `'` (selkey 0 → abs 1 → `└`) does not start a valid extension of
        // `=-` (`='` is not a prefix here) → select, not swallow / extend.
        let out = e.process_key('\'');
        assert!(
            matches!(out, ImeOutput::Commit(ref t) if t == "└"),
            "pressing ' after '=-' must select candidate index 1 (└), got {:?}",
            out
        );
        assert!(e.buffer().is_empty(), "buffer must be cleared after commit");
    }

    /// B26: can_extend() is the single source of truth for "does this key
    /// continue a valid entry" used by pagination-aware adapters before they
    /// treat a key as a candidate pick. It mirrors the extension checks in
    /// handle_composing / handle_ambiguous (buffer-only, no state change).
    #[test]
    fn test_can_extend_ambiguous() {
        let mut e = make_engine();
        e.process_key('='); // `=` has 區 + longer entries → Ambiguous
        assert!(e.can_extend('-'), "'=-' must extend");
        assert!(e.can_extend('\''), "'=' must extend");
        assert!(e.can_extend('a'), "'=a' must extend ('a' is a root in dayi3)");
        assert!(!e.can_extend('Q'), "'=Q' is not a valid prefix (no uppercase roots)");
    }

    /// B26 companion: can_extend in Composing (valid longer prefix, no
    /// candidates yet) — the B4 scenario verified through the shared helper.
    #[test]
    fn test_can_extend_composing() {
        let cin = r#"%ename b26
%cname B26
%selkey '[]-\"{}_
%keyname begin
a 甲
%keyname end
%chardef begin
a' 丁
%chardef end
"#;
        let toml = include_str!("../tests/data/dayi3.toml");
        let table = parse_cin(cin).unwrap();
        let config = parse_sidecar(toml).unwrap();
        let mut e = TableEngine::new(table, config);
        e.process_key('a'); // Composing (a' exists, no candidates yet)
        assert!(e.can_extend('\''), "selkey ' after 'a' extends (a' entry)");
        assert!(!e.can_extend('b'), "'ab' is not a valid prefix");
    }

    /// B29: a mode key (Dayi's `=`) pressed while an Ambiguous word is open
    /// must commit that word's first candidate (implicit selection) and begin
    /// composing the new `=X` extended word — parity with CandidateOpen.
    /// Old bug: `x` (Ambiguous, ≥11 candidates, on page 2) then `=` pushed
    /// `=` onto the buffer → `x=` is not a valid entry → do_reset() swallowed
    /// the key, so the `=X` extension (e.g. `=1`, `=a`) was unreachable.
    #[test]
    fn test_ambiguous_mode_key_implicit_selection() {
        let mut e = make_engine();
        // 'x' has 12 candidates AND many longer prefixes → Ambiguous.
        let out_x = e.process_key('x');
        assert!(matches!(out_x, ImeOutput::ShowCandidates(_)),
                "'x' should be Ambiguous (show candidates), got {:?}", out_x);
        assert!(e.candidates().len() >= 11,
                "'x' must have >=11 candidates for the page-2 repro, got {}",
                e.candidates().len());
        let first = e.candidates().first().cloned();

        // '=' is a mode key, NOT a selkey → old code fell through to the
        // buffer-push path and reset. It must instead commit the first
        // candidate and start composing with '='.
        match e.process_key('=') {
            ImeOutput::CommitAndCompose(word, next) => {
                assert_eq!(word, first.expect("'x' has candidates"),
                        "must commit the first candidate (implicit selection)");
                assert!(matches!(*next, ImeOutput::ShowCandidates(_))
                        || matches!(*next, ImeOutput::UpdatePreedit(_)),
                        "after commit the '=' should begin composing (e.g. '=a'), got {:?}",
                        next);
            }
            other => panic!("'=' after Ambiguous 'x' must be CommitAndCompose, got {:?}", other),
        }
        assert_eq!(e.buffer(), &['='], "buffer must now hold the mode key '=' for the =X word");
    }

    /// B30: `==` / `===` — the mode key used as a CONTINUATION of the same word
    /// (buffer already led by `=`) must EXTEND the buffer to `==` / `===` and show
    /// that word's real candidates (10 each in dayi3), NOT implicit-select 區 the
    /// way B29 does for a NEW word. B29's guard `!can_extend('=')` is what keeps
    /// the two apart (old B29 bug: typing `=` `=` committed 區 twice).
    #[test]
    fn test_mode_key_extends_same_word() {
        let mut e = make_engine();
        let out1 = e.process_key('=');
        assert!(matches!(out1, ImeOutput::ShowCandidates(_)),
                "'=' should be Ambiguous, got {:?}", out1);
        assert_eq!(e.buffer(), &['=']);

        let out2 = e.process_key('=');
        assert!(
            matches!(out2, ImeOutput::ShowCandidates(ref cl) if cl.len() == 10 && cl[0] != "區"),
            "second '=' must extend to '==' (10 candidates, not 區), got {:?}", out2);
        assert_eq!(e.buffer(), &['=', '='], "buffer must be '=='");

        let out3 = e.process_key('=');
        assert!(
            matches!(out3, ImeOutput::ShowCandidates(ref cl) if cl.len() == 10),
            "third '=' must extend to '===' (10 candidates), got {:?}", out3);
        assert_eq!(e.buffer(), &['=', '=', '='], "buffer must be '==='");
    }

    /// B44 was added 2026-11-30 (Composing + mode key → discard the dead
    /// prefix and restart on `=`) and **reverted the same day by user
    /// decision**: `=` is a plain root key, so it must follow the dead-buffer
    /// matrix like every other root (AGENTS.md 8.33). This test pins the
    /// reverted behavior: `m4` then `=` → `Reset` — buffer and key discarded,
    /// nothing committed, no restart on `=`.
    #[test]
    fn test_composing_dead_prefix_mode_key_resets() {
        let mut e = make_engine();
        e.process_key('m');
        let out2 = e.process_key('4');
        assert!(matches!(out2, ImeOutput::UpdatePreedit(_)),
                "m4 should be Composing, got {:?}", out2);
        let out = e.process_key('=');
        assert_eq!(out, ImeOutput::Reset,
                "'=' after dead prefix m4 must Reset like any dead root key");
        assert!(e.buffer().is_empty(), "the whole composition must be discarded");
    }

    /// B8: the '\x00' solo-modifier sentinel must be absorbed in every state and
    /// never pushed into the buffer (it leaked as NUL garbage otherwise).
    #[test]
    fn test_nul_sentinel_absorbed_idle() {
        let mut e = make_engine();
        let out = e.process_key('\x00');
        assert_eq!(out, ImeOutput::None);
        assert!(e.buffer().is_empty(), "idle buffer must stay empty");
    }

    #[test]
    fn test_nul_sentinel_absorbed_composing() {
        let mut e = make_engine();
        e.process_key('=');
        e.process_key('a');
        assert!(!e.buffer().is_empty(), "precondition: composing with buffer");
        let out = e.process_key('\x00');
        assert_eq!(out, ImeOutput::None);
        assert_eq!(e.buffer(), &['=', 'a'], "sentinel must not enter composing buffer");
    }

    // ── B22 completion: state-machine coverage gaps ─────────────────────

    /// A table where "a" has no exact entry but a longer entry "ab" exists,
    /// so "a" lands in Composing (UpdatePreedit) — used by the tests below.
    fn make_composing_table() -> TableEngine {
        let cin = r#"%ename b22
%cname B22
%selkey '[]-\"{}_
%keyname begin
a 甲
b 乙
%keyname end
%chardef begin
ab 丁
%chardef end
"#;
        let toml = include_str!("../tests/data/dayi3.toml");
        TableEngine::new(parse_cin(cin).unwrap(), parse_sidecar(toml).unwrap())
    }

    #[test]
    fn test_esc_in_idle_is_none() {
        let mut e = make_engine();
        assert_eq!(e.process_key('\x1b'), ImeOutput::None);
    }

    #[test]
    fn test_backspace_in_idle_returns_reset() {
        let mut e = make_engine();
        assert_eq!(e.process_key('\x08'), ImeOutput::Reset);
    }

    #[test]
    fn test_idle_non_root_key_is_none() {
        // Uppercase 'Q' is not a root key: the engine ignores it and the
        // adapter forwards the key to the app.
        let mut e = make_engine();
        assert_eq!(e.process_key('Q'), ImeOutput::None);
        assert!(e.buffer().is_empty());
    }

    #[test]
    fn test_esc_in_composing_resets() {
        let mut e = make_composing_table();
        e.process_key('a'); // Composing (no candidates, longer "ab" exists)
        assert_eq!(e.process_key('\x1b'), ImeOutput::Reset);
        assert!(e.buffer().is_empty());
    }

    #[test]
    fn test_esc_in_candidate_open_resets() {
        let mut e = make_engine();
        e.process_key(';');
        e.process_key(';');
        e.process_key(';'); // CandidateOpen
        assert_eq!(e.process_key('\x1b'), ImeOutput::Reset);
        assert!(e.buffer().is_empty());
        assert!(e.candidates().is_empty());
    }

    #[test]
    fn test_backspace_to_empty_buffer_resets() {
        let mut e = make_engine();
        e.process_key('=');
        let out = e.process_key('\x08');
        assert_eq!(out, ImeOutput::Reset);
        assert!(e.buffer().is_empty());
    }

    #[test]
    fn test_backspace_in_candidate_open_reopens_previous_word() {
        // ";;;" CandidateOpen → BS clears the candidate list and re-evaluates
        // ";;" (which has its own candidates → Ambiguous ShowCandidates).
        let mut e = make_engine();
        e.process_key(';');
        e.process_key(';');
        e.process_key(';');
        let out = e.process_key('\x08');
        assert!(matches!(out, ImeOutput::ShowCandidates(_)),
                "backspace from CandidateOpen must re-evaluate ';;', got {:?}", out);
        assert_eq!(e.buffer(), &[';', ';']);
    }

    #[test]
    fn test_space_in_composing_without_candidates_resets() {
        // Composing buffer has no exact entry → space confirms nothing: Reset.
        let mut e = make_composing_table();
        e.process_key('a');
        assert_eq!(e.process_key(' '), ImeOutput::Reset);
    }

    /// space_is_index0 = false: space in Ambiguous opens the candidate window
    /// (no index-0 selection), and selkeys then map WITHOUT the +1 shift.
    #[test]
    fn test_ambiguous_space_without_index0_opens_candidates() {
        let cin = include_str!("../tests/data/dayi3.cin");
        let toml = r#"
[mode]
mode_key = "="
[selection]
space_is_index0 = false
[commit]
auto_commit_single = true
"#;
        let mut e = TableEngine::new(parse_cin(cin).unwrap(), parse_sidecar(toml).unwrap());
        e.process_key('x'); // Ambiguous, 12 candidates, first is 水
        let out = e.process_key(' ');
        assert!(matches!(out, ImeOutput::ShowCandidates(_)),
                "space without space_is_index0 must open candidates, got {:?}", out);
        // selkey ' = index 0 → abs 0 (no shift) → first candidate 水
        let sel = e.process_key('\'');
        assert!(matches!(sel, ImeOutput::Commit(ref t) if t == "水"),
                "selkey 0 must select index 0 without the space shift, got {:?}", sel);
    }

    /// space_is_index0 = false + auto_commit_single: a single-candidate
    /// Ambiguous word commits directly on space.
    #[test]
    fn test_ambiguous_space_without_index0_single_auto_commits() {
        let cin = include_str!("../tests/data/dayi3.cin");
        let toml = r#"
[mode]
mode_key = "="
[selection]
space_is_index0 = false
[commit]
auto_commit_single = true
"#;
        let mut e = TableEngine::new(parse_cin(cin).unwrap(), parse_sidecar(toml).unwrap());
        e.process_key('='); // Ambiguous: exactly one candidate 區 + longer entries
        let out = e.process_key(' ');
        assert!(matches!(out, ImeOutput::Commit(ref t) if t == "區"),
                "space must auto-commit the single candidate, got {:?}", out);
    }

    #[test]
    fn test_ambiguous_invalid_key_resets() {
        // A non-root, non-selkey, non-mode key pushed onto an Ambiguous buffer
        // forms an invalid sequence → evaluate() resets (candidates empty and
        // no longer prefix).
        let mut e = make_engine();
        e.process_key('x'); // Ambiguous
        assert_eq!(e.process_key('Q'), ImeOutput::Reset);
        assert!(e.buffer().is_empty());
    }

    #[test]
    fn test_candidate_open_selkey_out_of_range_is_none() {
        let mut e = make_engine();
        e.process_key(';');
        e.process_key(';');
        e.process_key(';'); // CandidateOpen, 2 candidates
        // '{' = selkey index 7 → abs 8 > 2 → swallowed, buffer preserved
        assert_eq!(e.process_key('{'), ImeOutput::None);
        assert_eq!(e.buffer(), &[';', ';', ';']);
    }

    #[test]
    fn test_candidate_open_root_implicit_selection() {
        // A root key with the window open: commit candidate 0, start a new
        // word with that key (implicit selection, CommitAndCompose).
        let mut e = make_engine();
        e.process_key(';');
        e.process_key(';');
        e.process_key(';'); // CandidateOpen, first candidate 蟲
        match e.process_key('a') {
            ImeOutput::CommitAndCompose(word, next) => {
                assert_eq!(word, "蟲");
                assert!(matches!(*next, ImeOutput::ShowCandidates(_)),
                        "'a' must begin a new Ambiguous word, got {:?}", next);
            }
            other => panic!("root key in CandidateOpen must be CommitAndCompose, got {:?}", other),
        }
        assert_eq!(e.buffer(), &['a']);
    }

    #[test]
    fn test_candidate_open_mode_key_implicit_selection() {
        let mut e = make_engine();
        e.process_key(';');
        e.process_key(';');
        e.process_key(';'); // CandidateOpen, first candidate 蟲
        match e.process_key('=') {
            ImeOutput::CommitAndCompose(word, next) => {
                assert_eq!(word, "蟲");
                assert!(matches!(&*next, ImeOutput::ShowCandidates(cl) if cl == &["區".to_string()]),
                        "'=' must start the extend word (區), got {:?}", next);
            }
            other => panic!("mode key in CandidateOpen must be CommitAndCompose, got {:?}", other),
        }
        assert_eq!(e.buffer(), &['=']);
    }

    #[test]
    fn test_candidate_open_non_root_key_is_none() {
        let mut e = make_engine();
        e.process_key(';');
        e.process_key(';');
        e.process_key(';');
        assert_eq!(e.process_key('Q'), ImeOutput::None);
        assert_eq!(e.buffer(), &[';', ';', ';']);
    }

    #[test]
    fn test_candidate_open_space_without_index0_is_none() {
        let cin = include_str!("../tests/data/dayi3.cin");
        let toml = r#"
[mode]
mode_key = "="
[selection]
space_is_index0 = false
[commit]
auto_commit_single = true
"#;
        let mut e = TableEngine::new(parse_cin(cin).unwrap(), parse_sidecar(toml).unwrap());
        e.process_key(';');
        e.process_key(';');
        e.process_key(';'); // CandidateOpen
        // Without space_is_index0, space selects nothing and is not a root → swallow.
        assert_eq!(e.process_key(' '), ImeOutput::None);
        assert_eq!(e.buffer(), &[';', ';', ';']);
    }

    #[test]
    fn test_nul_sentinel_absorbed_ambiguous() {
        let mut e = make_engine();
        e.process_key('x'); // Ambiguous
        let out = e.process_key('\x00');
        assert_eq!(out, ImeOutput::None);
        assert_eq!(e.buffer(), &['x']);
    }

    #[test]
    fn test_nul_sentinel_absorbed_candidate_open() {
        let mut e = make_engine();
        e.process_key(';');
        e.process_key(';');
        e.process_key(';'); // CandidateOpen
        let out = e.process_key('\x00');
        assert_eq!(out, ImeOutput::None);
        assert_eq!(e.buffer(), &[';', ';', ';']);
    }

    /// B20: clone_box() must produce an independent engine that starts Idle,
    /// so each per-connection ClientState owns its own composition.
    #[test]
    fn test_clone_box_starts_idle_and_is_independent() {
        let mut e = make_engine();
        e.process_key('=');
        e.process_key('a'); // buffer "=a", candidates open
        let mut cloned = e.clone_box();
        assert!(cloned.buffer().is_empty(), "clone must start with an empty buffer");
        assert!(cloned.candidates().is_empty(), "clone must start with no candidates");
        // Driving the clone must not disturb the original.
        cloned.process_key('x');
        assert_eq!(e.buffer(), &['=', 'a'], "original buffer must be untouched");
        assert_eq!(cloned.buffer(), &['x']);
    }

    #[test]
    fn test_preedit_uses_keynames() {
        // dayi3 keynames: '=' → 區, 'a' → 人
        let mut e = make_engine();
        e.process_key('=');
        e.process_key('a');
        assert_eq!(e.preedit(), "區人");
    }

    #[test]
    fn test_selkeys_and_space_index0_accessors() {
        let e = make_engine();
        assert_eq!(e.selkeys(), &['\'', '[', ']', '-', '\\', '"', '{', '}', '_']);
        assert!(e.space_is_index0());
    }

    /// B45: entering the Composing state must clear the candidate list. The
    /// public `candidates()` view has to match the current buffer because the
    /// Android adapter reads it directly to decide selkey interception.
    /// Old bug: `m` (6 candidates) then `4` left buffer `m4` still carrying
    /// `m`'s 6 candidates, so Android committed a stale character.
    #[test]
    fn test_composing_clears_stale_candidates() {
        let mut e = make_engine();
        let out_m = e.process_key('m');
        assert!(matches!(out_m, ImeOutput::ShowCandidates(_)),
                "'m' is Ambiguous, got {:?}", out_m);
        assert_eq!(e.candidates().len(), 6, "'m' shows 6 candidates");

        // `m4` is a valid longer prefix with NO entry of its own → Composing.
        let out_4 = e.process_key('4');
        assert!(matches!(out_4, ImeOutput::UpdatePreedit(_)),
                "`m4` is Composing, got {:?}", out_4);
        assert!(e.candidates().is_empty(),
                "Composing must carry no candidates, got {:?}", e.candidates());
    }

    /// B45 downstream guard: with the stale list gone, a selkey on a Composing
    /// buffer keeps the engine's own swallow-and-keep rule (B4) in every
    /// adapter — the Android intercept layer can no longer commit `m`'s 2nd
    /// candidate while the buffer is `m4`.
    #[test]
    fn test_composing_selkey_keeps_buffer_never_stale_commit() {
        let mut e = make_engine();
        e.process_key('m');
        e.process_key('4'); // Composing, no candidates (B45)
        match e.process_key('\'') {
            ImeOutput::None => {}
            other => panic!("selkey on a Composing buffer must be swallowed, got {:?}", other),
        }
        assert_eq!(e.buffer(), &['m', '4'], "buffer must survive the swallowed selkey");
        assert!(e.candidates().is_empty(), "still no candidates, got {:?}", e.candidates());
    }

    /// The dead-buffer matrix, Composing half (documented decision, 2026-11-30):
    /// a table root key that cannot extend the buffer RESETS and loses the
    /// buffer — it must never implicit-commit. `=x` words stay reachable only
    /// through the mode-key branch (B44).
    #[test]
    fn test_dead_root_key_in_composing_resets() {
        let mut e = make_engine();
        e.process_key('m');
        e.process_key('4'); // Composing
        assert_eq!(e.process_key('q'), ImeOutput::Reset,
                "dead root key in Composing must Reset");
        assert!(e.buffer().is_empty(), "Reset clears the buffer");
    }
}
