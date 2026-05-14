#![cfg(windows)]

use crate::{dll_add_ref, dll_release, socket::DaemonClient, CLSID_HUKIIME, GUID_PROFILE};
use std::sync::Mutex;
use windows::{
    core::{implement, ComObject, Interface, Result, BSTR, GUID},
    Win32::{
        Foundation::{BOOL, LPARAM, WPARAM},
        UI::{
            Input::KeyboardAndMouse::*,
            TextServices::*,
        },
    },
};

#[implement(ITfTextInputProcessorEx, ITfKeyEventSink)]
pub struct HukiimeTextService {
    thread_mgr: Mutex<Option<ITfThreadMgr>>,
    client_id: Mutex<u32>,
    key_sink_cookie: Mutex<u32>,
    composing: Mutex<bool>,
    chinese_mode: Mutex<bool>,
    socket: Mutex<Option<DaemonClient>>,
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
    fn ActivateEx(
        &self,
        ptim: Option<&ITfThreadMgr>,
        tid: u32,
        dwflags: u32,
    ) -> Result<()> {
        let _ = dwflags;
        if let Some(mgr) = ptim {
            *self.thread_mgr.lock().unwrap() = Some(mgr.clone());
            *self.client_id.lock().unwrap() = tid;

            // Register key event sink so we intercept key presses.
            unsafe {
                let source: ITfSource = mgr.cast()?;
                let sink: ITfKeyEventSink = self.cast()?;
                let mut cookie = TF_INVALID_COOKIE;
                source.AdviseSink(&ITfKeyEventSink::IID, &sink, &mut cookie)?;
                *self.key_sink_cookie.lock().unwrap() = cookie;
            }

            // Send Activate to daemon.
            self.daemon_activate();
        }
        Ok(())
    }

    fn Deactivate(&self) -> Result<()> {
        // Unregister key sink.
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

        self.daemon_deactivate();
        *self.thread_mgr.lock().unwrap() = None;
        Ok(())
    }
}

// Blanket impl for the older ITfTextInputProcessor (required by some hosts).
impl ITfTextInputProcessor_Impl for HukiimeTextService_Impl {
    fn Activate(&self, ptim: Option<&ITfThreadMgr>, tid: u32) -> Result<()> {
        self.ActivateEx(ptim, tid, 0)
    }
    fn Deactivate(&self) -> Result<()> {
        ITfTextInputProcessorEx_Impl::Deactivate(self)
    }
}

// ── ITfKeyEventSink ───────────────────────────────────────────────────────────

impl ITfKeyEventSink_Impl for HukiimeTextService_Impl {
    fn OnSetFocus(&self, _fforeground: BOOL) -> Result<()> { Ok(()) }

    fn OnTestKeyDown(
        &self,
        _pic: Option<&ITfContext>,
        wparam: WPARAM,
        _lparam: LPARAM,
        pfeat: *mut BOOL,
    ) -> Result<()> {
        let eaten = self.should_eat_key(wparam.0 as u32);
        unsafe { *pfeat = BOOL::from(eaten); }
        Ok(())
    }

    fn OnTestKeyUp(
        &self,
        _pic: Option<&ITfContext>,
        _wparam: WPARAM,
        _lparam: LPARAM,
        pfeat: *mut BOOL,
    ) -> Result<()> {
        unsafe { *pfeat = BOOL::from(false); }
        Ok(())
    }

    fn OnKeyDown(
        &self,
        pic: Option<&ITfContext>,
        wparam: WPARAM,
        lparam: LPARAM,
        pfeat: *mut BOOL,
    ) -> Result<()> {
        let vk = wparam.0 as u32;
        if !self.should_eat_key(vk) {
            unsafe { *pfeat = BOOL::from(false); }
            return Ok(());
        }

        let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } as u16 & 0x8000 != 0;
        let ctrl  = unsafe { GetKeyState(VK_CONTROL.0 as i32) } as u16 & 0x8000 != 0;

        // Ctrl+Space: toggle Chinese mode.
        if ctrl && vk == VK_SPACE.0 as u32 {
            self.daemon_toggle_mode();
            unsafe { *pfeat = BOOL::from(true); }
            return Ok(());
        }

        let key_char = vk_to_char(vk, shift);
        if let Some(ch) = key_char {
            let responses = self.daemon_key(ch, shift);
            if let (Some(pic), Some(mgr)) = (pic, self.thread_mgr.lock().unwrap().as_ref()) {
                for resp in responses {
                    self.handle_response(pic, mgr, resp);
                }
            }
        }
        unsafe { *pfeat = BOOL::from(key_char.is_some()); }
        Ok(())
    }

    fn OnKeyUp(
        &self,
        _pic: Option<&ITfContext>,
        _wparam: WPARAM,
        _lparam: LPARAM,
        pfeat: *mut BOOL,
    ) -> Result<()> {
        unsafe { *pfeat = BOOL::from(false); }
        Ok(())
    }

    fn OnPreservedKey(
        &self,
        _pic: Option<&ITfContext>,
        _rguid: *const GUID,
        pfeat: *mut BOOL,
    ) -> Result<()> {
        unsafe { *pfeat = BOOL::from(false); }
        Ok(())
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
            v if (v >= 0x41 && v <= 0x5A)   // A-Z
              || (v >= 0x30 && v <= 0x39)    // 0-9
              || v == VK_SPACE.0 as u32
              || v == VK_BACK.0 as u32
              || v == VK_RETURN.0 as u32
              || v == VK_ESCAPE.0 as u32
              || v == VK_DELETE.0 as u32
              || v == VK_PRIOR.0 as u32      // PageUp
              || v == VK_NEXT.0 as u32       // PageDown
              // Symbol keys (US layout)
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
        // Send lone-Shift tap (key='\0', shift=true) which is the mode toggle signal.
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

    fn handle_response(
        &self,
        pic: &ITfContext,
        _mgr: &ITfThreadMgr,
        resp: crate::socket::Response,
    ) {
        match resp {
            crate::socket::Response::Commit { text } => {
                self.insert_text(pic, &text);
                *self.composing.lock().unwrap() = false;
            }
            crate::socket::Response::Preedit { text } => {
                *self.composing.lock().unwrap() = !text.is_empty();
                // TODO: show preedit via ITfComposition
            }
            crate::socket::Response::ShowCandidates { candidates } => {
                // TODO: show candidate window
                let _ = candidates;
            }
            crate::socket::Response::Reset => {
                *self.composing.lock().unwrap() = false;
                // TODO: clear preedit
            }
            crate::socket::Response::ModeChanged { chinese } => {
                *self.chinese_mode.lock().unwrap() = chinese;
            }
            crate::socket::Response::DeleteSurrounding { offset, nchars } => {
                self.delete_surrounding(pic, offset, nchars);
            }
            crate::socket::Response::Config { .. } => {}
            crate::socket::Response::None => {}
        }
    }

    fn insert_text(&self, pic: &ITfContext, text: &str) {
        unsafe {
            // Get an edit session to insert text.
            // We use a simple synchronous approach via ITfInsertAtSelection.
            let insert: Result<ITfInsertAtSelection> = pic.cast();
            if let Ok(insert) = insert {
                let tid = *self.client_id.lock().unwrap();
                let wide: Vec<u16> = text.encode_utf16().collect();
                let _ = insert.InsertTextAtSelection(
                    tid,
                    TF_IAS_NOQUERY,
                    &wide,
                    &mut None.into(),
                );
            }
        }
    }

    fn delete_surrounding(&self, _pic: &ITfContext, _offset: i32, _nchars: i32) {
        // TODO: implement via virtual key simulation (VK_BACK / VK_DELETE)
    }
}

// ── VK to char mapping (US layout) ───────────────────────────────────────────

fn vk_to_char(vk: u32, shift: bool) -> Option<char> {
    let ch = if shift {
        match vk {
            0x30 => ')', 0x31 => '!', 0x32 => '@', 0x33 => '#', 0x34 => '$',
            0x35 => '%', 0x36 => '^', 0x37 => '&', 0x38 => '*', 0x39 => '(',
            0x41..=0x5A => char::from_u32(vk)?, // A-Z uppercase
            0xBA => ':', 0xBB => '+', 0xBC => '<', 0xBD => '_', 0xBE => '>',
            0xBF => '?', 0xC0 => '~', 0xDB => '{', 0xDC => '|',
            0xDD => '}', 0xDE => '"',
            0x20 => ' ', 0x08 => '\x08', 0x0D => '\n',
            0x1B => '\x1b', 0x2E => '\x7f',
            0x21 => '\x0b', 0x22 => '\x0c', // PageUp/PageDown
            _ => return None,
        }
    } else {
        match vk {
            0x30..=0x39 => char::from_u32(vk)?, // 0-9
            0x41..=0x5A => char::from_u32(vk + 0x20)?, // a-z lowercase
            0xBA => ';', 0xBB => '=', 0xBC => ',', 0xBD => '-', 0xBE => '.',
            0xBF => '/', 0xC0 => '`', 0xDB => '[', 0xDC => '\\',
            0xDD => ']', 0xDE => '\'',
            0x20 => ' ', 0x08 => '\x08', 0x0D => '\n',
            0x1B => '\x1b', 0x2E => '\x7f',
            0x21 => '\x0b', 0x22 => '\x0c', // PageUp/PageDown
            _ => return None,
        }
    };
    Some(ch)
}
