#![cfg(windows)]

use crate::{dll_add_ref, dll_release, socket::DaemonClient};
use std::{mem::ManuallyDrop, sync::Mutex};
use windows::{
    core::{implement, ComObject, Interface, Ref, Result, BOOL, GUID},
    Win32::{
        Foundation::{LPARAM, WPARAM},
        UI::{
            Input::KeyboardAndMouse::*,
            TextServices::*,
        },
    },
};

#[implement(ITfTextInputProcessorEx, ITfKeyEventSink, ITfCompositionSink)]
pub struct HukiimeTextService {
    thread_mgr: Mutex<Option<ITfThreadMgr>>,
    client_id: Mutex<u32>,
    key_sink_cookie: Mutex<u32>,
    composing: Mutex<bool>,
    chinese_mode: Mutex<bool>,
    socket: Mutex<Option<DaemonClient>>,
    composition: Mutex<Option<ITfComposition>>,
    selkeys: Mutex<Vec<char>>,
    space_is_index0: Mutex<bool>,
    candidate_hwnd: Mutex<usize>,
}

impl HukiimeTextService {
    pub fn new() -> ComObject<Self> {
        dll_add_ref();
        ComObject::new(Self {
            thread_mgr: Mutex::new(None),
            client_id: Mutex::new(0),
            key_sink_cookie: Mutex::new(TF_INVALID_COOKIE),
            composing: Mutex::new(false),
            chinese_mode: Mutex::new(false),
            socket: Mutex::new(DaemonClient::connect().ok()),
            composition: Mutex::new(None),
            selkeys: Mutex::new(Vec::new()),
            space_is_index0: Mutex::new(false),
            candidate_hwnd: Mutex::new(0),
        })
    }

    /// Borrow self as ITfTextInputProcessorEx without AddRef (ManuallyDrop prevents Release).
    /// Safe within _Impl methods because `self` IS the COM object and its lifetime is
    /// guaranteed by the caller holding at least one reference.
    unsafe fn borrow_as_impl_iface(raw: *const HukiimeTextService_Impl) -> ManuallyDrop<ITfTextInputProcessorEx> {
        ManuallyDrop::new(ITfTextInputProcessorEx::from_raw(raw as *mut std::ffi::c_void))
    }
}

impl Drop for HukiimeTextService {
    fn drop(&mut self) {
        dll_release();
    }
}

// ── ITfTextInputProcessorEx ───────────────────────────────────────────────────

impl ITfTextInputProcessorEx_Impl for HukiimeTextService_Impl {
    fn ActivateEx(
        &self,
        ptim: Ref<'_, ITfThreadMgr>,
        tid: u32,
        _dwflags: u32,
    ) -> Result<()> {
        crate::tsf_log("ActivateEx: called");
        if let Some(mgr) = (*ptim).as_ref() {
            crate::tsf_log("ActivateEx: got thread mgr");
            *self.thread_mgr.lock().unwrap() = Some(mgr.clone());
            *self.client_id.lock().unwrap() = tid;
            self.daemon_activate();
            crate::tsf_log("ActivateEx: done");
        } else {
            crate::tsf_log("ActivateEx: ptim was None");
        }
        Ok(())
    }
}

impl ITfTextInputProcessor_Impl for HukiimeTextService_Impl {
    fn Activate(&self, ptim: Ref<'_, ITfThreadMgr>, tid: u32) -> Result<()> {
        self.ActivateEx(ptim, tid, 0)
    }

    fn Deactivate(&self) -> Result<()> {
        crate::tsf_log("Deactivate: called");
        let cookie = *self.key_sink_cookie.lock().unwrap();
        if cookie != TF_INVALID_COOKIE {
            if let Some(mgr) = self.thread_mgr.lock().unwrap().as_ref() {
                unsafe {
                    if let Ok(source) = mgr.cast::<ITfSource>() {
                        let _ = source.UnadviseSink(cookie);
                    }
                }
            }
            *self.key_sink_cookie.lock().unwrap() = TF_INVALID_COOKIE;
        }

        crate::candidate_window::hide_candidate_window(
            *self.candidate_hwnd.lock().unwrap()
        );
        self.daemon_deactivate();
        *self.thread_mgr.lock().unwrap() = None;
        Ok(())
    }
}

// ── ITfCompositionSink ────────────────────────────────────────────────────────

impl ITfCompositionSink_Impl for HukiimeTextService_Impl {
    fn OnCompositionTerminated(
        &self,
        _ec: u32,
        _pcomposition: Ref<'_, ITfComposition>,
    ) -> Result<()> {
        *self.composition.lock().unwrap() = None;
        *self.composing.lock().unwrap() = false;
        Ok(())
    }
}

// ── ITfKeyEventSink ───────────────────────────────────────────────────────────

impl ITfKeyEventSink_Impl for HukiimeTextService_Impl {
    fn OnSetFocus(&self, _fforeground: BOOL) -> Result<()> { Ok(()) }

    fn OnTestKeyDown(
        &self,
        _pic: Ref<'_, ITfContext>,
        wparam: WPARAM,
        _lparam: LPARAM,
    ) -> Result<BOOL> {
        Ok(BOOL::from(self.should_eat_key(wparam.0 as u32)))
    }

    fn OnTestKeyUp(
        &self,
        _pic: Ref<'_, ITfContext>,
        _wparam: WPARAM,
        _lparam: LPARAM,
    ) -> Result<BOOL> {
        Ok(BOOL::from(false))
    }

    fn OnKeyDown(
        &self,
        pic: Ref<'_, ITfContext>,
        wparam: WPARAM,
        _lparam: LPARAM,
    ) -> Result<BOOL> {
        let vk = wparam.0 as u32;
        if !self.should_eat_key(vk) {
            return Ok(BOOL::from(false));
        }

        let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } as u16 & 0x8000 != 0;
        let ctrl  = unsafe { GetKeyState(VK_CONTROL.0 as i32) } as u16 & 0x8000 != 0;

        if ctrl && vk == VK_SPACE.0 as u32 {
            self.daemon_toggle_mode();
            return Ok(BOOL::from(true));
        }
        if vk == VK_PRIOR.0 as u32 {
            self.daemon_page_up();
            return Ok(BOOL::from(true));
        }
        if vk == VK_NEXT.0 as u32 {
            self.daemon_page_down();
            return Ok(BOOL::from(true));
        }

        let key_char = vk_to_char(vk, shift);
        if let Some(ch) = key_char {
            let responses = self.daemon_key(ch, shift);
            if let Some(pic_ref) = (*pic).as_ref() {
                let mgr_guard = self.thread_mgr.lock().unwrap();
                if let Some(mgr) = mgr_guard.as_ref() {
                    for resp in responses {
                        self.handle_response(pic_ref, mgr, resp);
                    }
                }
            }
        }
        Ok(BOOL::from(key_char.is_some()))
    }

    fn OnKeyUp(
        &self,
        _pic: Ref<'_, ITfContext>,
        _wparam: WPARAM,
        _lparam: LPARAM,
    ) -> Result<BOOL> {
        Ok(BOOL::from(false))
    }

    fn OnPreservedKey(
        &self,
        _pic: Ref<'_, ITfContext>,
        _rguid: *const GUID,
    ) -> Result<BOOL> {
        Ok(BOOL::from(false))
    }
}

// ── Key routing helpers ───────────────────────────────────────────────────────

impl HukiimeTextService_Impl {
    fn should_eat_key(&self, vk: u32) -> bool {
        let composing = *self.composing.lock().unwrap();
        let chinese = *self.chinese_mode.lock().unwrap();
        if !chinese && !composing { return false; }
        matches!(
            vk,
            v if (v >= 0x41 && v <= 0x5A)
              || (v >= 0x30 && v <= 0x39)
              || v == VK_SPACE.0 as u32
              || v == VK_BACK.0 as u32
              || v == VK_RETURN.0 as u32
              || v == VK_ESCAPE.0 as u32
              || v == VK_DELETE.0 as u32
              || v == VK_PRIOR.0 as u32
              || v == VK_NEXT.0 as u32
              || matches!(v, 0xBA | 0xBB | 0xBC | 0xBD | 0xBE | 0xBF
                           | 0xC0 | 0xDB | 0xDC | 0xDD | 0xDE)
        )
    }

    fn daemon_activate(&self) {
        if let Some(client) = self.socket.lock().unwrap().as_mut() {
            let responses = client.send_activate();
            for resp in responses {
                match resp {
                    crate::socket::Response::ModeChanged { chinese } => {
                        *self.chinese_mode.lock().unwrap() = chinese;
                    }
                    crate::socket::Response::Config { selkeys, space_is_index0 } => {
                        *self.selkeys.lock().unwrap() = selkeys;
                        *self.space_is_index0.lock().unwrap() = space_is_index0;
                    }
                    _ => {}
                }
            }
        }
    }

    fn daemon_deactivate(&self) {
        if let Some(client) = self.socket.lock().unwrap().as_mut() {
            client.send_deactivate();
        }
        *self.composing.lock().unwrap() = false;
    }

    fn daemon_toggle_mode(&self) {
        if let Some(client) = self.socket.lock().unwrap().as_mut() {
            let responses = client.send_key('\x00', true);
            for resp in responses {
                if let crate::socket::Response::ModeChanged { chinese } = resp {
                    *self.chinese_mode.lock().unwrap() = chinese;
                }
            }
        }
    }

    fn daemon_key(&self, ch: char, shift: bool) -> Vec<crate::socket::Response> {
        if let Some(client) = self.socket.lock().unwrap().as_mut() {
            client.send_key(ch, shift)
        } else {
            vec![]
        }
    }

    fn daemon_page_up(&self) {
        if let Some(client) = self.socket.lock().unwrap().as_mut() {
            client.send_page_up();
        }
    }

    fn daemon_page_down(&self) {
        if let Some(client) = self.socket.lock().unwrap().as_mut() {
            client.send_page_down();
        }
    }

    fn handle_response(
        &self,
        pic: &ITfContext,
        _mgr: &ITfThreadMgr,
        resp: crate::socket::Response,
    ) {
        match resp {
            crate::socket::Response::Commit { text } => {
                self.end_composition(pic);
                self.insert_text(pic, &text);
                *self.composing.lock().unwrap() = false;
                crate::candidate_window::hide_candidate_window(
                    *self.candidate_hwnd.lock().unwrap()
                );
            }
            crate::socket::Response::Preedit { text } => {
                let is_empty = text.is_empty();
                self.set_preedit(pic, &text);
                *self.composing.lock().unwrap() = !is_empty;
                if is_empty {
                    crate::candidate_window::hide_candidate_window(
                        *self.candidate_hwnd.lock().unwrap()
                    );
                }
            }
            crate::socket::Response::ShowCandidates { candidates } => {
                let selkeys = self.selkeys.lock().unwrap().clone();
                crate::candidate_window::show_candidates(
                    *self.candidate_hwnd.lock().unwrap(),
                    &candidates,
                    &selkeys,
                );
            }
            crate::socket::Response::Reset => {
                self.end_composition(pic);
                *self.composing.lock().unwrap() = false;
                crate::candidate_window::hide_candidate_window(
                    *self.candidate_hwnd.lock().unwrap()
                );
            }
            crate::socket::Response::ModeChanged { chinese } => {
                *self.chinese_mode.lock().unwrap() = chinese;
            }
            crate::socket::Response::DeleteSurrounding { offset, nchars } => {
                self.delete_surrounding(pic, offset, nchars);
            }
            crate::socket::Response::Config { selkeys, space_is_index0 } => {
                *self.selkeys.lock().unwrap() = selkeys;
                *self.space_is_index0.lock().unwrap() = space_is_index0;
            }
            crate::socket::Response::None => {}
        }
    }

    fn insert_text(&self, pic: &ITfContext, text: &str) {
        unsafe {
            if let Ok(insert) = pic.cast::<ITfInsertAtSelection>() {
                let tid = *self.client_id.lock().unwrap();
                let wide: Vec<u16> = text.encode_utf16().collect();
                let _ = insert.InsertTextAtSelection(tid, TF_IAS_NOQUERY, &wide);
            }
        }
    }

    fn set_preedit(&self, pic: &ITfContext, text: &str) {
        let tid = *self.client_id.lock().unwrap();
        unsafe {
            if text.is_empty() {
                self.end_composition(pic);
                return;
            }

            let wide: Vec<u16> = text.encode_utf16().collect();

            // Update existing composition range in-place if possible.
            {
                let comp_guard = self.composition.lock().unwrap();
                if let Some(comp) = comp_guard.as_ref() {
                    if let Ok(range) = comp.GetRange() {
                        let _ = range.SetText(tid, 0, &wide);
                        return;
                    }
                }
            }

            // Insert text and start composition over the returned range.
            if let Ok(insert) = pic.cast::<ITfInsertAtSelection>() {
                if let Ok(range) = insert.InsertTextAtSelection(tid, TF_IAS_NOQUERY, &wide) {
                    if let Ok(ctx_comp) = pic.cast::<ITfContextComposition>() {
                        // Get ITfCompositionSink by borrowing self via the COM ABI.
                        let borrowed = HukiimeTextService::borrow_as_impl_iface(self);
                        let sink: Result<ITfCompositionSink> = borrowed.cast();
                        let sink_ref = sink.as_ref().ok().map(|s| s as &ITfCompositionSink);
                        if let Ok(comp) = ctx_comp.StartComposition(tid, Some(&range), sink_ref) {
                            *self.composition.lock().unwrap() = Some(comp);
                        }
                    }
                }
            }
        }
    }

    fn end_composition(&self, _pic: &ITfContext) {
        let tid = *self.client_id.lock().unwrap();
        if let Some(comp) = self.composition.lock().unwrap().take() {
            unsafe { let _ = comp.EndComposition(tid); }
        }
    }

    fn delete_surrounding(&self, _pic: &ITfContext, offset: i32, nchars: i32) {
        let vk = if offset < 0 { VK_BACK } else { VK_DELETE };
        let count = nchars.max(1) as usize;

        let mut inputs: Vec<INPUT> = Vec::with_capacity(count * 2);
        for _ in 0..count {
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT { wVk: vk, ..Default::default() },
                },
            });
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT { wVk: vk, dwFlags: KEYEVENTF_KEYUP, ..Default::default() },
                },
            });
        }
        unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32); }
    }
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
