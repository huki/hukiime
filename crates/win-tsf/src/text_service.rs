#![cfg(windows)]

// TSF text service: key routing + in-process engine (bypass design).
//
// This file is the Windows twin of the daemon `process_message` in
// `hukiime-socket/src/server.rs`. Every rule that runs on Linux (Shift+
// printable literal, page>0 selection interception, B45 candidate clearing,
// ImeOutput mapping) is mirrored here so engine behavior is identical on
// every platform.
//
// TSF document access must run inside an edit session: the object also
// implements ITfEditSession. OnKeyDown computes the action list under the
// state lock, then RequestEditSession(TF_ES_SYNC) delivers it to
// DoEditSession, where the document calls happen with the edit cookie.
// The state mutex is never held across a call into the app.

use crate::engine::EngineBundle;
use crate::{dll_add_ref, dll_release};
use ime_core::{ImeEngine, ImeOutput};
use std::sync::Mutex;
use windows::{
    core::{implement, ComObject, ComObjectInterface, Interface, Ref, Result, BOOL, GUID},
    Win32::{
        Foundation::{LPARAM, WPARAM},
        UI::{Input::KeyboardAndMouse::*, TextServices::*},
    },
};

const PAGE_SIZE: usize = 10;

/// Default insert flags (value 0): the text IS written. The windows crate
/// exports no name for 0. Do NOT use TF_IAS_QUERYONLY (2) here — that flag
/// only queries and writes nothing.
const TF_IAS_INSERT: INSERT_TEXT_AT_SELECTION_FLAGS = INSERT_TEXT_AT_SELECTION_FLAGS(0);

/// What the UI layer must do after a key — the in-process twin of
/// `ServerMessage` without the wire protocol.
#[derive(Clone)]
enum Action {
    Commit(String),
    Preedit(String),
    ShowCandidates,
    Reset,
}

/// Per-app composition state. A TSF DLL is loaded in-process per app, so
/// one TextService instance = one app (the bypass twin of the daemon's
/// per-connection `ClientState`, B20).
struct AdapterState {
    engine: Option<EngineBundle>,
    all_candidates: Vec<String>,
    candidate_page: usize,
    chinese_mode: bool,
    /// chinese_mode not yet initialized from the engine's sidecar config.
    mode_init: bool,
}

impl AdapterState {
    fn reset_composition(&mut self) {
        if let Some(b) = self.engine.as_mut() {
            b.engine.reset();
        }
        self.all_candidates.clear();
        self.candidate_page = 0;
    }

    fn raw_buffer(&self) -> String {
        self.engine
            .as_ref()
            .map(|b| b.engine.buffer().iter().collect())
            .unwrap_or_default()
    }
}

#[implement(ITfTextInputProcessorEx, ITfKeyEventSink, ITfCompositionSink, ITfEditSession)]
pub struct HukiimeTextService {
    thread_mgr: Mutex<Option<ITfThreadMgr>>,
    client_id: Mutex<u32>,
    /// True between a successful `AdviseKeyEventSink` and its unadvise.
    /// The keystroke manager keys the sink by client id, not by a cookie.
    key_sink_advised: Mutex<bool>,
    state: Mutex<AdapterState>,
    composition: Mutex<Option<ITfComposition>>,
    candidate_hwnd: Mutex<usize>,
    // Shift-tap detection (the NUL-sentinel family from switching.rs):
    // a lone Shift tap toggles zh/en; any other key pressed before the
    // release cancels it (B32 combo rule).
    shift_pending: Mutex<bool>,
    shift_combo: Mutex<bool>,
    // Edit-session handoff: actions computed in OnKeyDown, applied in
    // DoEditSession with the real edit cookie.
    pending_actions: Mutex<Vec<Action>>,
    pending_ctx: Mutex<Option<ITfContext>>,
}

impl HukiimeTextService {
    pub fn new() -> ComObject<Self> {
        dll_add_ref();
        ComObject::new(Self {
            thread_mgr: Mutex::new(None),
            client_id: Mutex::new(0),
            key_sink_advised: Mutex::new(false),
            state: Mutex::new(AdapterState {
                engine: None,
                all_candidates: Vec::new(),
                candidate_page: 0,
                chinese_mode: false,
                mode_init: false,
            }),
            composition: Mutex::new(None),
            candidate_hwnd: Mutex::new(0),
            shift_pending: Mutex::new(false),
            shift_combo: Mutex::new(false),
            pending_actions: Mutex::new(Vec::new()),
            pending_ctx: Mutex::new(None),
        })
    }
}

impl Drop for HukiimeTextService {
    fn drop(&mut self) {
        dll_release();
    }
}

// ── ITfTextInputProcessorEx ───────────────────────────────────────────────────

impl ITfTextInputProcessorEx_Impl for HukiimeTextService_Impl {
    fn ActivateEx(&self, ptim: Ref<'_, ITfThreadMgr>, tid: u32, _dwflags: u32) -> Result<()> {
        crate::tsf_log(&format!("ActivateEx: called host={} tid={tid}", crate::host_exe_name()));
        let Some(mgr) = ptim.cloned() else {
            crate::tsf_log("ActivateEx: ptim was null");
            return Ok(());
        };
        *self.thread_mgr.lock().unwrap() = Some(mgr.clone());
        *self.client_id.lock().unwrap() = tid;

        // Install the key event sink (the bypass twin of "socket connect").
        // The sink belongs on the KEYSTROKE MANAGER, not on the thread
        // manager's ITfSource: the thread manager does not accept an
        // ITfKeyEventSink and returns 0x80040202 (TSF_E_NOCONNECTION).
        // The thread-manager object also implements ITfKeystrokeMgr, so we
        // QueryInterface (cast) for it — this is the Microsoft sample and
        // weasel pattern: kbmgr.AdviseKeyEventSink(tid, sink, TRUE).
        // fForeground=true: our sink must receive ordinary keys, not only
        // preserved keys. The sink is keyed by tid (no cookie), so Deactivate
        // unadvises with the same tid.
        unsafe {
            match mgr.cast::<ITfKeystrokeMgr>() {
                Ok(kbmgr) => {
                    let sink = ComObjectInterface::<ITfKeyEventSink>::as_interface_ref(self);
                    match kbmgr.AdviseKeyEventSink(tid, sink, true) {
                        Ok(()) => {
                            *self.key_sink_advised.lock().unwrap() = true;
                            crate::tsf_log("ActivateEx: key sink advised");
                        }
                        Err(e) => {
                            crate::tsf_log(&format!("ActivateEx: AdviseKeyEventSink failed {e}"))
                        }
                    }
                }
                Err(e) => crate::tsf_log(&format!("ActivateEx: cast to ITfKeystrokeMgr failed {e}")),
            }
        }

        self.on_activate();
        crate::tsf_log("ActivateEx: done");
        Ok(())
    }
}

impl ITfTextInputProcessor_Impl for HukiimeTextService_Impl {
    fn Activate(&self, ptim: Ref<'_, ITfThreadMgr>, tid: u32) -> Result<()> {
        self.ActivateEx(ptim, tid, 0)
    }

    fn Deactivate(&self) -> Result<()> {
        crate::tsf_log("Deactivate: called");
        let advised = *self.key_sink_advised.lock().unwrap();
        if advised {
            *self.key_sink_advised.lock().unwrap() = false;
            let tid = *self.client_id.lock().unwrap();
            if let Some(mgr) = self.thread_mgr.lock().unwrap().as_ref() {
                unsafe {
                    if let Ok(kbmgr) = mgr.cast::<ITfKeystrokeMgr>() {
                        let _ = kbmgr.UnadviseKeyEventSink(tid);
                    }
                }
            }
        }

        // The daemon resets the composition on Deactivate (B2/B35 rules).
        {
            let mut st = self.state.lock().unwrap();
            st.reset_composition();
            *self.shift_pending.lock().unwrap() = false;
            *self.shift_combo.lock().unwrap() = false;
        }
        self.end_composition_standalone();
        crate::candidate_window::hide_candidate_window(*self.candidate_hwnd.lock().unwrap());
        *self.thread_mgr.lock().unwrap() = None;
        Ok(())
    }
}

// ── ITfCompositionSink ────────────────────────────────────────────────────────

impl ITfCompositionSink_Impl for HukiimeTextService_Impl {
    fn OnCompositionTerminated(
        &self,
        _ecwrite: u32,
        _pcomposition: Ref<'_, ITfComposition>,
    ) -> Result<()> {
        *self.composition.lock().unwrap() = None;
        // The app deleted the composition (undo, direct edit): drop the
        // buffer so the mirror does not stay stale (the B38 rule).
        self.state.lock().unwrap().reset_composition();
        crate::candidate_window::hide_candidate_window(*self.candidate_hwnd.lock().unwrap());
        Ok(())
    }
}

// ── ITfKeyEventSink ───────────────────────────────────────────────────────────

impl ITfKeyEventSink_Impl for HukiimeTextService_Impl {
    fn OnSetFocus(&self, _fforeground: BOOL) -> Result<()> {
        Ok(())
    }

    fn OnTestKeyDown(&self, _pic: Ref<'_, ITfContext>, wparam: WPARAM, _lparam: LPARAM) -> Result<BOOL> {
        Ok(BOOL::from(self.should_eat_key(wparam.0 as u32)))
    }

    fn OnTestKeyUp(&self, _pic: Ref<'_, ITfContext>, wparam: WPARAM, _lparam: LPARAM) -> Result<BOOL> {
        // Only Shift releases are observed (tap detection).
        Ok(BOOL::from(is_shift_vk(wparam.0 as u32)))
    }

    fn OnKeyDown(&self, pic: Ref<'_, ITfContext>, wparam: WPARAM, _lparam: LPARAM) -> Result<BOOL> {
        let vk = wparam.0 as u32;

        // Modifier presses: observed for tap/cancel bookkeeping only —
        // always forwarded to the app (return FALSE).
        if is_shift_vk(vk) {
            *self.shift_pending.lock().unwrap() = true;
            *self.shift_combo.lock().unwrap() = false;
            return Ok(BOOL::from(false));
        }
        if is_ctrl_vk(vk) || is_alt_vk(vk) {
            *self.shift_combo.lock().unwrap() = true;
            return Ok(BOOL::from(false));
        }
        *self.shift_combo.lock().unwrap() = true;

        if !self.should_eat_key(vk) {
            return Ok(BOOL::from(false));
        }
        let Some(pic_ref) = pic.as_ref() else {
            return Ok(BOOL::from(false));
        };

        let shift = key_down(VK_SHIFT);
        let ctrl = key_down(VK_CONTROL);

        // Ctrl+Space: zh/en toggle (works in every switching style, like
        // ClientMessage::SetChineseMode on the daemon).
        if ctrl && vk == VK_SPACE.0 as u32 {
            self.toggle_mode(pic_ref);
            return Ok(BOOL::from(true));
        }

        let Some(ch) = vk_to_char(vk, shift) else {
            return Ok(BOOL::from(false));
        };
        let actions = self.key_event(ch, shift);
        self.apply_actions(pic_ref, actions);
        Ok(BOOL::from(true))
    }

    fn OnKeyUp(&self, pic: Ref<'_, ITfContext>, wparam: WPARAM, _lparam: LPARAM) -> Result<BOOL> {
        let vk = wparam.0 as u32;
        if is_shift_vk(vk) {
            let pending = *self.shift_pending.lock().unwrap();
            let combo = *self.shift_combo.lock().unwrap();
            *self.shift_pending.lock().unwrap() = false;
            if pending && !combo {
                // A lone Shift tap: the NUL-sentinel toggle (switching.rs).
                if let Some(pic_ref) = pic.as_ref() {
                    self.toggle_mode(pic_ref);
                }
            }
        }
        Ok(BOOL::from(false))
    }

    fn OnPreservedKey(&self, _pic: Ref<'_, ITfContext>, _rguid: *const GUID) -> Result<BOOL> {
        Ok(BOOL::from(false))
    }
}

// ── ITfEditSession ────────────────────────────────────────────────────────────

impl ITfEditSession_Impl for HukiimeTextService_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        let actions = std::mem::take(&mut *self.pending_actions.lock().unwrap());
        let Some(ctx) = self.pending_ctx.lock().unwrap().clone() else {
            return Ok(());
        };
        for action in actions {
            match action {
                Action::Commit(text) => {
                    self.end_composition_doc(&ctx, ec);
                    self.insert_text_doc(&ctx, ec, &text);
                    crate::candidate_window::hide_candidate_window(
                        *self.candidate_hwnd.lock().unwrap(),
                    );
                }
                Action::Preedit(text) => {
                    let empty = text.is_empty();
                    self.set_preedit_doc(&ctx, ec, &text);
                    if empty {
                        crate::candidate_window::hide_candidate_window(
                            *self.candidate_hwnd.lock().unwrap(),
                        );
                    }
                }
                Action::ShowCandidates => self.show_page(),
                Action::Reset => {
                    self.end_composition_doc(&ctx, ec);
                    crate::candidate_window::hide_candidate_window(
                        *self.candidate_hwnd.lock().unwrap(),
                    );
                }
            }
        }
        Ok(())
    }
}

// ── In-process adapter logic (twin of server.rs process_message) ─────────────

impl HukiimeTextService_Impl {
    /// Activate = the daemon's `Activate` message: clear the composition,
    /// (re)load the engine when the files changed (Android 8.15 hot-reload
    /// pattern).
    fn on_activate(&self) {
        {
            let mut st = self.state.lock().unwrap();
            let need_load = match st.engine.as_ref() {
                None => true,
                Some(b) => b.changed(),
            };
            if need_load {
                match EngineBundle::load() {
                    Ok(b) => {
                        crate::tsf_log(&format!("engine loaded: {}", b.ime_name));
                        if !st.mode_init {
                            st.chinese_mode = b.switching.default_chinese;
                            st.mode_init = true;
                        }
                        st.engine = Some(b);
                    }
                    Err(e) => crate::tsf_log(&format!("engine load failed: {e:#}")),
                }
            }
            st.reset_composition();
        }

        // Create the candidate window once per app (this thread has the
        // app's message loop).
        let mut hwnd = self.candidate_hwnd.lock().unwrap();
        if *hwnd == 0 {
            *hwnd = crate::candidate_window::create_candidate_window();
        }
    }

    /// zh/en toggle. Mirrors the daemon mode switch: commit the raw
    /// leftover buffer first, then flip.
    fn toggle_mode(&self, pic: &ITfContext) {
        let raw = {
            let mut st = self.state.lock().unwrap();
            let raw = st.raw_buffer();
            st.reset_composition();
            st.chinese_mode = !st.chinese_mode;
            raw
        };
        if !raw.is_empty() {
            self.apply_actions(pic, vec![Action::Commit(raw)]);
        }
        crate::candidate_window::hide_candidate_window(*self.candidate_hwnd.lock().unwrap());
        crate::tsf_log(&format!(
            "mode -> {}",
            if self.state.lock().unwrap().chinese_mode { "zh" } else { "en" }
        ));
    }

    /// One printable/control key through the full adapter pipeline.
    /// All state mutation happens under the state lock, before any TSF
    /// document call (reentrancy rule at the top of this file). The state
    /// fields are destructured so the engine borrow and the page-list
    /// borrows stay disjoint.
    fn key_event(&self, ch: char, shift: bool) -> Vec<Action> {
        let mut guard = self.state.lock().unwrap();
        let AdapterState { engine, all_candidates, candidate_page, .. } = &mut *guard;
        let Some(bundle) = engine.as_mut() else {
            return Vec::new();
        };
        let space_is_index0 = bundle.engine.space_is_index0();
        let selkeys: Vec<char> = bundle.engine.selkeys().to_vec();

        // Shift + printable: commit the shifted literal and clear the buffer,
        // UNLESS the key is an in-range selkey with the candidate window
        // open (then it selects below) — the 8.9 gcin/xcin/PIME rule.
        if shift && !ch.is_ascii_control() && !ch.is_whitespace() {
            let selkey_active = selkeys
                .iter()
                .position(|&k| k == ch)
                .map(|i| *candidate_page * PAGE_SIZE + sidecar::abs_index(space_is_index0, i))
                .is_some_and(|abs| abs < all_candidates.len());
            if !selkey_active {
                bundle.engine.reset();
                all_candidates.clear();
                *candidate_page = 0;
                return vec![Action::Commit(ch.to_string())];
            }
        }

        // Page>0 selection interception (B3): selkeys on a later page commit
        // from the shell-side list; out-of-range selkeys are swallowed so the
        // engine never commits a page-0 candidate from its stale full list.
        if *candidate_page > 0 && !all_candidates.is_empty() {
            let rel = if ch == ' ' && space_is_index0 {
                Some(0usize)
            } else {
                selkeys
                    .iter()
                    .position(|&k| k == ch)
                    .map(|i| sidecar::abs_index(space_is_index0, i))
            };
            if let Some(rel) = rel {
                let abs = *candidate_page * PAGE_SIZE + rel;
                if abs < all_candidates.len() {
                    let text = all_candidates[abs].clone();
                    bundle.engine.reset();
                    all_candidates.clear();
                    *candidate_page = 0;
                    return vec![Action::Commit(text)];
                }
                return Vec::new();
            }
        }

        if ch == '\x0b' {
            // PageUp
            if !all_candidates.is_empty() && *candidate_page > 0 {
                *candidate_page -= 1;
                return vec![Action::ShowCandidates];
            }
            return Vec::new();
        }
        if ch == '\x0c' {
            // PageDown
            if !all_candidates.is_empty()
                && (*candidate_page + 1) * PAGE_SIZE < all_candidates.len()
            {
                *candidate_page += 1;
                return vec![Action::ShowCandidates];
            }
            return Vec::new();
        }
        if ch == '\x1b' {
            bundle.engine.reset();
            all_candidates.clear();
            *candidate_page = 0;
            return vec![Action::Reset];
        }

        let has_buffer = !bundle.engine.buffer().is_empty();
        let output = bundle.engine.process_key(ch);

        match output {
            ImeOutput::Commit(text) => {
                all_candidates.clear();
                *candidate_page = 0;
                vec![Action::Commit(text)]
            }
            ImeOutput::UpdatePreedit(text) => {
                // B45: this buffer has no candidates — drop the page list.
                all_candidates.clear();
                *candidate_page = 0;
                vec![Action::Preedit(text)]
            }
            ImeOutput::ShowCandidates(candidates) => {
                let preedit_text = bundle.engine.preedit();
                *all_candidates = candidates;
                *candidate_page = 0;
                let mut actions = Vec::new();
                if !preedit_text.is_empty() {
                    actions.push(Action::Preedit(preedit_text));
                }
                actions.push(Action::ShowCandidates);
                actions
            }
            ImeOutput::CommitAndCompose(text, next) => {
                all_candidates.clear();
                *candidate_page = 0;
                let mut actions = vec![Action::Commit(text)];
                match *next {
                    ImeOutput::UpdatePreedit(t) => actions.push(Action::Preedit(t)),
                    ImeOutput::ShowCandidates(c) => {
                        let preedit_text = bundle.engine.preedit();
                        *all_candidates = c;
                        *candidate_page = 0;
                        if !preedit_text.is_empty() {
                            actions.push(Action::Preedit(preedit_text));
                        }
                        actions.push(Action::ShowCandidates);
                    }
                    ImeOutput::Commit(t) => actions.push(Action::Commit(t)),
                    ImeOutput::Reset => actions.push(Action::Reset),
                    _ => {}
                }
                actions
            }
            ImeOutput::Reset => {
                all_candidates.clear();
                *candidate_page = 0;
                // An idle Backspace never reaches here: should_eat_key only
                // claims editing keys while composing, so the daemon's
                // DeleteSurrounding branch is unreachable on Windows.
                if !has_buffer && !matches!(ch, '\x08' | '\n' | '\x1b' | '\x7f' | '\x00') {
                    vec![Action::Commit(ch.to_string())]
                } else {
                    vec![Action::Reset]
                }
            }
            ImeOutput::None => {
                if !has_buffer && !matches!(ch, '\x08' | '\n' | '\x1b' | '\x7f' | '\x00') {
                    vec![Action::Commit(ch.to_string())]
                } else {
                    Vec::new()
                }
            }
        }
    }

    // ── applying actions through a synchronous edit session ──────────────────

    fn apply_actions(&self, pic: &ITfContext, actions: Vec<Action>) {
        if actions.is_empty() {
            return;
        }
        let tid = *self.client_id.lock().unwrap();
        // weasel's two known-good flag combos: the sync mode bit MUST be
        // paired with an access bit. TF_ES_SYNC alone (no READ/READWRITE)
        // is invalid and msctf answers E_INVALIDARG — the old attempt list
        // wasted the first call on exactly that.
        for flags in [
            TF_ES_SYNC | TF_ES_READWRITE,
            TF_ES_ASYNCDONTCARE | TF_ES_READWRITE,
        ] {
            *self.pending_actions.lock().unwrap() = actions.clone();
            *self.pending_ctx.lock().unwrap() = Some(pic.clone());
            let outcome = unsafe {
                let ses = ComObjectInterface::<ITfEditSession>::as_interface_ref(self);
                pic.RequestEditSession(tid, ses, flags)
            };
            match outcome {
                Ok(hr) if hr.is_ok() => return,
                Ok(hr) => crate::tsf_log(&format!("edit session failed: {hr:?} (flags={:08x}, tid={tid})", flags.0)),
                Err(e) => crate::tsf_log(&format!("RequestEditSession failed: {e} (flags={:08x}, tid={tid})", flags.0)),
            }
        }
        *self.pending_actions.lock().unwrap() = Vec::new();
    }

    fn show_page(&self) {
        let page = {
            let st = self.state.lock().unwrap();
            let selkeys = st
                .engine
                .as_ref()
                .map(|b| b.engine.selkeys().to_vec())
                .unwrap_or_default();
            let space_is_index0 = st
                .engine
                .as_ref()
                .is_some_and(|b| b.engine.space_is_index0());
            let labels = candidate_labels(&selkeys, space_is_index0);
            (page_candidates(&st.all_candidates, st.candidate_page), labels)
        };
        let hwnd = *self.candidate_hwnd.lock().unwrap();
        crate::candidate_window::show_candidates(hwnd, &page.0, &page.1);
    }

    // ── document operations (only from DoEditSession, with a valid ec) ───────

    fn insert_text_doc(&self, pic: &ITfContext, ec: u32, text: &str) {
        unsafe {
            if let Ok(insert) = pic.cast::<ITfInsertAtSelection>() {
                let wide: Vec<u16> = text.encode_utf16().collect();
                if let Ok(range) = insert.InsertTextAtSelection(ec, TF_IAS_INSERT, &wide) {
                    // B56: InsertTextAtSelection does NOT move the caret. With the
                    // caret still at the insert position, the NEXT insert lands
                    // before the text just written, so a typed sentence came out in
                    // reverse order (VM: 往前加不是往後加). Publish an empty caret at
                    // the end of the inserted range instead.
                    self.set_caret_after(pic, ec, &range, wide.len() as i32);
                }
            }
        }
    }

    /// Collapse `range` to an empty range just after its text and make it the
    /// document selection (weasel's caret-move pattern: ShiftStart to the end,
    /// then ITfContext::SetSelection with TF_AE_NONE).
    fn set_caret_after(&self, pic: &ITfContext, ec: u32, range: &ITfRange, cch: i32) {
        unsafe {
            if range
                .ShiftStart(ec, cch, std::ptr::null_mut(), std::ptr::null())
                .is_err()
            {
                crate::tsf_log("set_caret_after: ShiftStart failed");
                return;
            }
            let Ok(dup) = range.Clone() else { return };
            let sel = TF_SELECTION {
                range: std::mem::ManuallyDrop::new(Some(dup)),
                style: TF_SELECTIONSTYLE {
                    ase: TF_AE_NONE,
                    fInterimChar: false.into(),
                },
            };
            if pic.SetSelection(ec, std::slice::from_ref(&sel)).is_err() {
                crate::tsf_log("set_caret_after: SetSelection failed");
            }
            // The field is ManuallyDrop (windows-rs suppresses the drop glue),
            // so release our Clone() reference by hand once the call is done.
            drop(std::mem::ManuallyDrop::into_inner(sel.range));
        }
    }

    fn set_preedit_doc(&self, pic: &ITfContext, ec: u32, text: &str) {
        if text.is_empty() {
            self.end_composition_doc(pic, ec);
            return;
        }
        let wide: Vec<u16> = text.encode_utf16().collect();

        // Update the existing composition range in place when possible.
        unsafe {
            let comp_guard = self.composition.lock().unwrap();
            if let Some(comp) = comp_guard.as_ref() {
                if let Ok(range) = comp.GetRange() {
                    if range.SetText(ec, 0, &wide).is_ok() {
                        return;
                    }
                }
            }
        }

        // Insert the text (flags 0: written), then start a composition over
        // the range of the inserted text.
        unsafe {
            let Ok(insert) = pic.cast::<ITfInsertAtSelection>() else {
                return;
            };
            let Ok(range) = insert.InsertTextAtSelection(ec, TF_IAS_INSERT, &wide) else {
                return;
            };
            let Ok(ctx_comp) = pic.cast::<ITfContextComposition>() else {
                return;
            };
            let sink = ComObjectInterface::<ITfCompositionSink>::as_interface_ref(self);
            if let Ok(comp) = ctx_comp.StartComposition(ec, &range, sink) {
                // Replace any stale handle (the old one failed GetRange above).
                *self.composition.lock().unwrap() = Some(comp);
            }
        }
    }

    fn end_composition_doc(&self, _pic: &ITfContext, ec: u32) {
        if let Some(comp) = self.composition.lock().unwrap().take() {
            unsafe {
                // Clear the composition text first: EndComposition alone LEAVES
                // the preedit (key names) in the document.
                if let Ok(range) = comp.GetRange() {
                    let _ = range.SetText(ec, 0, &[]);
                }
                let _ = comp.EndComposition(ec);
            }
        }
    }

    /// Best-effort EndComposition outside an edit session (Deactivate).
    /// TfEditCookie values are not valid here; most apps end the
    /// composition on their own, and a failure only leaves the markup.
    fn end_composition_standalone(&self) {
        if let Some(comp) = self.composition.lock().unwrap().take() {
            unsafe {
                let _ = comp.EndComposition(0);
            }
        }
    }

    // ── key routing (mirrors the daemon/adapter routing ladder) ──────────────

    fn should_eat_key(&self, vk: u32) -> bool {
        // Shift presses/releases: claimed for tap detection; the key itself
        // is still forwarded (OnKeyDown returns FALSE). Ctrl/Alt presses are
        // claimed only to record the combo flag (also forwarded).
        if is_shift_vk(vk) || is_ctrl_vk(vk) || is_alt_vk(vk) {
            return true;
        }
        let ctrl = key_down(VK_CONTROL);
        let alt = key_down(VK_MENU);
        // Ctrl+Space is the mode toggle; every other Ctrl/Alt combo belongs
        // to the app (Wayland: forward).
        if ctrl && vk == VK_SPACE.0 as u32 {
            return true;
        }
        if ctrl || alt {
            return false;
        }

        let st = self.state.lock().unwrap();
        if st.engine.is_none() || !st.chinese_mode {
            return false;
        }
        let composing = st
            .engine
            .as_ref()
            .is_some_and(|b| !b.engine.buffer().is_empty());

        // Editing keys: only while composing; an idle field edits through
        // the app (XIM note 13 / Wayland routing table).
        if matches!(vk, v if v == VK_SPACE.0 as u32
            || v == VK_BACK.0 as u32
            || v == VK_RETURN.0 as u32
            || v == VK_ESCAPE.0 as u32
            || v == VK_DELETE.0 as u32)
        {
            return composing;
        }
        if vk == VK_PRIOR.0 as u32 || vk == VK_NEXT.0 as u32 {
            return !st.all_candidates.is_empty();
        }
        // Root keys / selkeys: always to the engine in Chinese mode.
        matches!(
            vk,
            v if (0x41..=0x5A).contains(&v)
              || (0x30..=0x39).contains(&v)
              || matches!(v, 0xBA | 0xBB | 0xBC | 0xBD | 0xBE | 0xBF
                           | 0xC0 | 0xDB | 0xDC | 0xDD | 0xDE)
        )
    }
}

// ── helpers ───────────────────────────────────────────────────────────────────

fn page_candidates(all: &[String], page: usize) -> Vec<String> {
    let start = page * PAGE_SIZE;
    all.iter().skip(start).take(PAGE_SIZE).cloned().collect()
}

/// Candidate row labels, slot 0 = "␣" when space selects candidate 0
/// (the GTK3/Qt6/B33-B34 label rule).
fn candidate_labels(selkeys: &[char], space_is_index0: bool) -> Vec<String> {
    let mut labels = Vec::with_capacity(selkeys.len() + 1);
    if space_is_index0 {
        labels.push("␣".to_string());
    }
    labels.extend(selkeys.iter().map(|c| c.to_string()));
    labels
}

fn key_down(vk: VIRTUAL_KEY) -> bool {
    (unsafe { GetKeyState(vk.0 as i32) }) < 0
}

fn is_shift_vk(vk: u32) -> bool {
    matches!(vk, v if v == VK_SHIFT.0 as u32 || v == VK_LSHIFT.0 as u32 || v == VK_RSHIFT.0 as u32)
}

fn is_ctrl_vk(vk: u32) -> bool {
    matches!(vk, v if v == VK_CONTROL.0 as u32 || v == VK_LCONTROL.0 as u32 || v == VK_RCONTROL.0 as u32)
}

fn is_alt_vk(vk: u32) -> bool {
    matches!(vk, v if v == VK_MENU.0 as u32 || v == VK_LMENU.0 as u32 || v == VK_RMENU.0 as u32)
}

// ── VK to char mapping (US layout) ───────────────────────────────────────────

fn vk_to_char(vk: u32, shift: bool) -> Option<char> {
    let ch = if shift {
        match vk {
            0x30 => ')', 0x31 => '!', 0x32 => '@', 0x33 => '#', 0x34 => '$',
            0x35 => '%', 0x36 => '^', 0x37 => '&', 0x38 => '*', 0x39 => '(',
            0x41..=0x5A => char::from_u32(vk)?,
            0xBA => ':', 0xBB => '+', 0xBC => '<', 0xBD => '_', 0xBE => '>',
            0xBF => '?', 0xC0 => '~', 0xDB => '{', 0xDC => '|',
            0xDD => '}', 0xDE => '"',
            0x20 => ' ', 0x08 => '\x08', 0x0D => '\n',
            0x1B => '\x1b', 0x2E => '\x7f',
            0x21 => '\x0b', 0x22 => '\x0c',
            _ => return None,
        }
    } else {
        match vk {
            0x30..=0x39 => char::from_u32(vk)?,
            0x41..=0x5A => char::from_u32(vk + 0x20)?,
            0xBA => ';', 0xBB => '=', 0xBC => ',', 0xBD => '-', 0xBE => '.',
            0xBF => '/', 0xC0 => '`', 0xDB => '[', 0xDC => '\\',
            0xDD => ']', 0xDE => '\'',
            0x20 => ' ', 0x08 => '\x08', 0x0D => '\n',
            0x1B => '\x1b', 0x2E => '\x7f',
            0x21 => '\x0b', 0x22 => '\x0c',
            _ => return None,
        }
    };
    Some(ch)
}
