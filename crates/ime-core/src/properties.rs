//! Property-based invariants for the engine state machine.
//!
//! Every property below encodes a rule that at least one historical bug (B#)
//! violated. They are checked over random key sequences on the real dayi3
//! table, with proptest shrinking to a minimal counterexample on failure.
//!
//! | Property                          | Bug class it pins down                       |
//! |-----------------------------------|----------------------------------------------|
//! | `nul_never_enters_buffer`         | B8  (sentinel leaked into buffer)            |
//! | `extend_beats_selection`          | B4/B24/B25/B26/B27 (select-vs-extend order)  |
//! | `mode_key_never_swallowed`        | B29/B30 (mode key survives outside Composing) |
//! | `state_matches_buffer`            | B38-class (stale composing flags)            |
//! | `candidates_match_trie`           | B2/B3/B45 (stale candidates committed)       |
//! | `dead_root_key_matrix`            | the documented dead-buffer decision          |
//! | `enter_commits_raw_buffer`        | Enter contract (fcitx5-compatible)           |
//! | `esc_always_clears`               | state machine ESC edge                       |
//! | `clone_is_independent`            | B20 (per-connection state)                   |

use crate::{CinTable, ImeEngine, ImeOutput, SidecarConfig, State, TableEngine};
use proptest::prelude::*;
use std::sync::OnceLock;

static TABLE: OnceLock<CinTable> = OnceLock::new();
static CONFIG: OnceLock<SidecarConfig> = OnceLock::new();

fn table() -> &'static CinTable {
    TABLE.get_or_init(|| cin_parser::parse(include_str!("../tests/data/dayi3.cin")).unwrap())
}

fn config() -> &'static SidecarConfig {
    CONFIG.get_or_init(|| sidecar::parse(include_str!("../tests/data/dayi3.toml")).unwrap())
}

fn engine() -> TableEngine {
    TableEngine::new(table().clone(), config().clone())
}

/// Alphabet: every character the adapters can send — table roots, selkeys,
/// the mode key, plus the control keys (ESC BS Enter Del NUL).
fn alphabet() -> &'static Vec<char> {
    static ALPHA: OnceLock<Vec<char>> = OnceLock::new();
    ALPHA.get_or_init(|| {
        let mut v: Vec<char> = table().keyname.keys().copied().collect();
        v.extend(table().trie.children.keys());
        v.extend(config().selection.selkeys.iter());
        v.extend(config().mode.mode_key.iter());
        v.extend(['\x1b', '\x08', '\n', '\x7f', '\x00', ' ', 'q', '@'].iter());
        v.sort_unstable();
        v.dedup();
        v
    })
}

fn key_seq() -> impl Strategy<Value = Vec<char>> {
    prop::collection::vec(prop::sample::select(alphabet().clone()), 0..64)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// B8: the solo-modifier sentinel must be absorbed in every state and
    /// must never appear in the buffer or in any commit.
    #[test]
    fn nul_never_enters_buffer(seq in key_seq()) {
        let mut e = engine();
        for k in &seq {
            let out = e.process_key(*k);
            prop_assert!(!e.buffer().contains(&'\0'), "NUL in buffer");
            if let ImeOutput::Commit(t) | ImeOutput::CommitAndCompose(t, _) = &out {
                prop_assert!(!t.contains('\0'), "NUL in commit: {:?}", t);
            }
        }
    }

    /// B4/B24/B25/B26/B27 meta-invariant: whenever the key continues a valid
    /// longer entry, it must extend the buffer — in EVERY state, whether or
    /// not the key is also a selkey. The only legal commit for an extendable
    /// key is `auto_commit_single` of the NEWLY completed entry (buffer+key);
    /// committing a candidate of the OLD buffer is the B25-class fault.
    #[test]
    fn extend_beats_selection(seq in key_seq()) {
        let mut e = engine();
        for k in &seq {
            let extendable = e.can_extend(*k);
            let non_idle = e.state != State::Idle;
            let len = e.buffer().len();
            let mut completed = e.buffer().to_vec();
            completed.push(*k);
            let out = e.process_key(*k);
            if extendable && non_idle {
                match &out {
                    ImeOutput::CommitAndCompose(..) => prop_assert!(
                        false, "key {:?} implicit-selected while extendable", k),
                    ImeOutput::Commit(t) => {
                        let want = table().trie.get(&completed);
                        prop_assert!(want.len() == 1 && &want[0] == t,
                            "key {:?} committed {:?} from the OLD buffer, not {:?}", k, t, want);
                    }
                    _ => prop_assert_eq!(e.buffer().len(), len + 1,
                        "key {:?} did not extend (out {:?})", k, out),
                }
            }
        }
    }

    /// B29/B30: the mode key (Dayi `=`) opens an extended word. In every
    /// state except Composing it must survive — it either extends the current
    /// buffer (B30: `==`, `===`) or restarts composition on its own (B29 in
    /// Ambiguous; CandidateOpen root-key branch) — so the buffer must always
    /// END with the mode key afterwards. Composing is excluded: B44 (which
    /// made the mode key restart there) was reverted by user decision — in
    /// Composing the mode key follows the dead-root-key rule and Resets.
    #[test]
    fn mode_key_never_swallowed(seq in key_seq()) {
        let mk = config().mode.mode_key.unwrap();
        let mut e = engine();
        for k in &seq {
            e.process_key(*k);
        }
        prop_assume!(e.state != State::Composing);
        // mode key alone is a valid entry in this table, so the buffer must
        // never end up empty right after pressing it.
        let out = e.process_key(mk);
        prop_assert!(
            e.buffer().ends_with(&[mk]),
            "mode key lost: out {:?} buffer {:?}", out, e.buffer()
        );
    }

    /// Engine-internal invariant: a non-empty buffer and a non-Idle state
    /// are equivalent. (B38 was this exact invariant broken at the adapter
    /// mirror `ctx->composing`.)
    #[test]
    fn state_matches_buffer(seq in key_seq()) {
        let mut e = engine();
        for k in &seq {
            e.process_key(*k);
            prop_assert_eq!(e.state != State::Idle, !e.buffer().is_empty(),
                "state/buffer desync after {:?}", k);
        }
    }

    /// B2/B3/B45: the visible candidate list must always be exactly the trie's
    /// answer for the current buffer — never a stale page, and never the list of
    /// a shorter prefix left behind in the Composing state.
    #[test]
    fn candidates_match_trie(seq in key_seq()) {
        let mut e = engine();
        for k in &seq {
            e.process_key(*k);
            let want = table().trie.get(e.buffer());
            prop_assert_eq!(e.candidates(), want,
                "stale candidates after {:?}", k);
        }
    }

    /// The dead-buffer matrix (AGENTS.md: documented decision, 2026-11-30).
    /// A table root key that is neither a selkey nor the mode key, and that
    /// cannot extend the current buffer, must RESET in Composing and Ambiguous
    /// — it must never implicit-commit the current candidates. Implicit
    /// selection for such a key exists only in CandidateOpen, which is our
    /// stand-in for gcin's full-code boundary (`gtab-press-full-auto-send`).
    /// Pinned so that any future change to this matrix is a deliberate
    /// decision, not an accident; no external IME (gcin 2.9.4 / PIME / DIME /
    /// Dayi 8.0) implicit-commits on a dead root key.
    #[test]
    fn dead_root_key_matrix(seq in key_seq()) {
        let mut e = engine();
        for (i, k) in seq.iter().enumerate() {
            let dead = e.state == State::Composing || e.state == State::Ambiguous;
            let open = e.state == State::CandidateOpen;
            let root = table().keyname.contains_key(k);
            let mode = config().mode.mode_key == Some(*k);
            let sel = config().selection.selkeys.contains(k);
            let extends = e.can_extend(*k);
            let out = e.process_key(*k);
            if mode && !sel && !extends {
                // The mode key follows the matrix in Composing (B44 reverted:
                // dead prefix + `=` → Reset). Ambiguous is the documented
                // exception kept by user decision: the B29 branch
                // implicit-selects and restarts on `=` (the candidate window
                // is already open there), so only CandidateOpen is asserted.
                if open {
                    prop_assert!(
                        matches!(out, ImeOutput::CommitAndCompose(..)),
                        "mode key {:?} in CandidateOpen must implicit-select, got {:?}",
                        k,
                        out
                    );
                }
            }
            if root && !mode && !sel && !extends {
                if dead {
                    prop_assert_eq!(
                        out,
                        ImeOutput::Reset,
                        "dead root key {:?} after {:?} must Reset, not implicit-commit",
                        k,
                        &seq[..=i]
                    );
                } else if open {
                    prop_assert!(
                        matches!(out, ImeOutput::CommitAndCompose(..)),
                        "dead root key {:?} in CandidateOpen must implicit-select, got {:?}",
                        k,
                        out
                    );
                }
            }
        }
    }

    /// Enter contract: whenever the buffer is non-empty, Enter commits the
    /// raw key sequence (fcitx5-compatible) and clears the engine.
    #[test]
    fn enter_commits_raw_buffer(seq in key_seq()) {
        let mut e = engine();
        for k in &seq {
            e.process_key(*k);
        }
        let raw: String = e.buffer().iter().collect();
        if !raw.is_empty() {
            let out = e.process_key('\n');
            prop_assert_eq!(out, ImeOutput::Commit(raw));
            prop_assert!(e.buffer().is_empty());
        }
    }

    /// ESC from any reachable state clears buffer and candidates.
    #[test]
    fn esc_always_clears(seq in key_seq()) {
        let mut e = engine();
        for k in &seq {
            e.process_key(*k);
        }
        e.process_key('\x1b');
        prop_assert!(e.buffer().is_empty());
        prop_assert!(e.candidates().is_empty());
        prop_assert_eq!(e.state, State::Idle);
    }

    /// B20: `clone_box` gives each connection an independent composition;
    /// driving the clone must not touch the original.
    #[test]
    fn clone_is_independent(seq in key_seq(), seq2 in key_seq()) {
        let mut e = engine();
        for k in &seq {
            e.process_key(*k);
        }
        let buf = e.buffer().to_vec();
        let cands = e.candidates().to_vec();
        let mut c = e.clone_box();
        for k in &seq2 {
            c.process_key(*k);
        }
        prop_assert_eq!(e.buffer(), buf.as_slice());
        prop_assert_eq!(e.candidates(), cands.as_slice());
    }
}
