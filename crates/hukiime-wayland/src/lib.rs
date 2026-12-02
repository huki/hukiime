pub mod text_input_v3 {
    use wayland_client;
    use wayland_client::protocol::*;
    pub mod __interfaces {
        use wayland_backend;
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocols/text-input-unstable-v3.xml");
    }
    use self::__interfaces::*;
    wayland_scanner::generate_client_code!("protocols/text-input-unstable-v3.xml");
}

pub mod input_method_v2 {
    #![allow(dead_code, non_camel_case_types, unused_unsafe, unused_variables)]
    #![allow(non_upper_case_globals, non_snake_case, unused_imports)]
    #![allow(missing_docs, clippy::all)]

    use super::text_input_v3;
    use wayland_client;
    use wayland_client::protocol::*;

    pub mod __interfaces {
        use super::super::text_input_v3::__interfaces::*;
        use wayland_backend;
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocols/input-method-unstable-v2.xml");
    }
    use self::__interfaces::*;
    use super::text_input_v3::zwp_text_input_v3;

    wayland_scanner::generate_client_code!("protocols/input-method-unstable-v2.xml");
}

pub mod virtual_keyboard_v1 {
    #![allow(dead_code, non_camel_case_types, unused_unsafe, unused_variables)]
    #![allow(non_upper_case_globals, non_snake_case, unused_imports)]
    #![allow(missing_docs, clippy::all)]

    use wayland_client;
    use wayland_client::protocol::*;

    pub mod __interfaces {
        use wayland_backend;
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocols/virtual-keyboard-unstable-v1.xml");
    }
    use self::__interfaces::*;

    wayland_scanner::generate_client_code!("protocols/virtual-keyboard-unstable-v1.xml");
}

use hukiime_socket::{socket_path, ClientMessage, Modifiers, ServerMessage};
use input_method_v2::{
    zwp_input_method_keyboard_grab_v2, zwp_input_method_manager_v2, zwp_input_method_v2,
    zwp_input_popup_surface_v2,
};
use wayland_client::protocol::{wl_buffer, wl_shm_pool, wl_surface};
use cairo::{Context, Format, ImageSurface};
use std::io::{BufRead, BufReader, Write};
use std::os::fd::AsFd;
use std::os::unix::io::AsRawFd;
use std::os::unix::net::UnixStream;
use std::time::Instant;
use virtual_keyboard_v1::{
    zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1,
    zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
};
use wayland_client::{
    delegate_noop,
    protocol::{wl_compositor, wl_keyboard, wl_registry, wl_seat, wl_shm},
    Connection, Dispatch, QueueHandle, WEnum,
};

pub struct SocketClient {
    writer: UnixStream,
    reader: BufReader<UnixStream>,
}

impl SocketClient {
    pub fn connect() -> anyhow::Result<Self> {
        let path = socket_path();
        let stream = UnixStream::connect(&path)?;
        // Long failsafe timeout only: normal termination is via None sentinel.
        stream.set_read_timeout(Some(std::time::Duration::from_secs(5)))?;
        let reader = BufReader::new(stream.try_clone()?);
        Ok(Self {
            writer: stream,
            reader,
        })
    }

    /// Raw fd of the daemon socket for the main-loop poll. `try_clone` shares
    /// the same underlying connection (and receive buffer) as `reader`, so this
    /// fd reports POLLIN exactly when a server-initiated push batch is queued.
    pub fn reader_fd(&self) -> i32 {
        self.writer.as_raw_fd()
    }

    /// Read one line (trimmed) or `None` on EOF/parse-level error.
    fn read_line(&mut self) -> Option<String> {
        let mut line = String::new();
        match self.reader.read_line(&mut line) {
            Ok(0) | Err(_) => None,
            Ok(_) => {
                let t = line.trim().to_string();
                if t.is_empty() { return None; }
                Some(t)
            }
        }
    }

    /// Read the **first** line of a batch: either the `Reply` marker line
    /// (this batch is a reply to our request) or some payload message (this
    /// batch is a server-initiated push). Returns the decoded first line.
    fn read_first_line(&mut self) -> Option<ServerMessage> {
        let line = self.read_line()?;
        serde_json::from_str::<ServerMessage>(&line).ok()
    }

    /// Read the remainder of a batch (after the first line) up to and
    /// including the `None` terminator. The `None` sentinel itself is
    /// consumed and not returned.
    fn read_body(&mut self) -> Vec<ServerMessage> {
        let mut msgs = Vec::new();
        loop {
            let Some(line) = self.read_line() else { break };
            match serde_json::from_str::<ServerMessage>(&line) {
                Ok(ServerMessage::None) => break,
                Ok(m) => msgs.push(m),
                Err(_) => continue,
            }
        }
        msgs
    }

    /// Read one full batch: first line + rest of body.
    fn read_batch(&mut self) -> (Option<ServerMessage>, Vec<ServerMessage>) {
        let first = self.read_first_line();
        let body = self.read_body();
        (first, body)
    }

    pub fn send(&mut self, msg: ClientMessage) -> Vec<ServerMessage> {
        let json = match serde_json::to_string(&msg) {
            Ok(j) => j,
            Err(_) => return vec![],
        };
        if writeln!(self.writer, "{}", json).is_err() {
            // Daemon may have restarted — reconnect and retry once (GTK3/Qt6 parity).
            if !self.reconnect() {
                return vec![];
            }
            if writeln!(self.writer, "{}", json).is_err() {
                return vec![];
            }
        }
        let _ = self.writer.flush();
        self.read_reply()
    }

    /// Read responses until we consume this request's **reply** batch. Any
    /// push batch (no `Reply` marker) encountered first is applied as
    /// server-initiated traffic and we keep waiting — a push can NEVER be
    /// consumed as this request's reply (protocol guarantee via the
    /// first-line marker). Returns the concatenation of all batches read,
    /// in arrival order, ending at the reply batch.
    pub fn read_reply(&mut self) -> Vec<ServerMessage> {
        let mut out = Vec::new();
        loop {
            let (first, body) = self.read_batch();
            match first {
                Some(ServerMessage::Reply) => {
                    // This batch is the reply to our request.
                    out.extend(body);
                    return out;
                }
                Some(_) => {
                    // Push batch: apply its first line + body, keep waiting.
                    if let Some(f) = first {
                        out.push(f);
                    }
                    out.extend(body);
                }
                None => {
                    // EOF/error: return whatever we have so far.
                    return out;
                }
            }
        }
    }

    /// Non-blocking drain of server-initiated push batches (e.g. a
    /// `ModeChanged` the daemon sends when *another* client — the tray —
    /// flips the shared zh/en mode). Uses `poll(fd,0)` gating so we never
    /// block waiting for data that isn't there yet. Stops as soon as no
    /// more data is queued (an empty batch also guards against spinning on
    /// POLLHUP).
    pub fn drain_pushes(&mut self) -> Vec<ServerMessage> {
        let mut out = Vec::new();
        let fd = self.reader_fd();
        loop {
            // Data may already sit in BufReader's internal buffer: the kernel
            // can deliver two batches in one read, and after consuming the
            // first, `poll` on the fd reports nothing while the second waits
            // in the user-space buffer (push delayed until the next event).
            // Gate on the buffer first; only poll when it is empty.
            let buffered = !self.reader.buffer().is_empty();
            if !buffered {
                let mut pfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
                let rc = unsafe { libc::poll(&mut pfd, 1, 0) };
                if rc <= 0 || (pfd.revents & (libc::POLLIN | libc::POLLHUP)) == 0 {
                    break;
                }
            }
            // One push batch: first line is always a payload (never `Reply`),
            // so read_first_line + read_body is the whole batch.
            let (first, body) = self.read_batch();
            match first {
                Some(f) => {
                    out.push(f);
                    out.extend(body);
                }
                None => break, // EOF/error
            }
        }
        out
    }

    fn reconnect(&mut self) -> bool {
        match Self::connect() {
            Ok(fresh) => {
                self.writer = fresh.writer;
                self.reader = fresh.reader;
                true
            }
            Err(_) => false,
        }
    }
}

pub struct CandidateWindow {
    current_candidates: Vec<String>,
    visible: bool,
    surface: Option<wl_surface::WlSurface>,
    popup: Option<zwp_input_popup_surface_v2::ZwpInputPopupSurfaceV2>,
    selkeys: Vec<char>,
    space_is_index0: bool,
    vertical: bool,
    // Keep previous frame's buffer alive until after the next commit so the
    // compositor is never reading a buffer we've already freed.
    _prev_buffer: Option<wl_buffer::WlBuffer>,
    _prev_pool: Option<wl_shm_pool::WlShmPool>,
}

impl CandidateWindow {
    pub fn new() -> Self {
        Self {
            current_candidates: vec![],
            visible: false,
            surface: None,
            popup: None,
            selkeys: vec!['\'', '[', ']', '-', '\\', '"', '{', '}', '_'],
            space_is_index0: true,
            vertical: false,
            _prev_buffer: None,
            _prev_pool: None,
        }
    }
    pub fn update_selkeys(&mut self, selkeys: Vec<char>, space_is_index0: bool) {
        self.selkeys = selkeys;
        self.space_is_index0 = space_is_index0;
    }
    pub fn update_layout(&mut self, vertical: bool) {
        self.vertical = vertical;
    }
    fn create_popup(
        &mut self,
        compositor: &wl_compositor::WlCompositor,
        shm: &wl_shm::WlShm,
        im: &zwp_input_method_v2::ZwpInputMethodV2,
        qh: &QueueHandle<ImeState>,
    ) {
        let surface = compositor.create_surface(qh, ());
        let popup = im.get_input_popup_surface(&surface, qh, ());
        self.surface = Some(surface);
        self.popup = Some(popup);
        self.draw(shm, qh);
    }

    fn selkey_for(&self, i: usize) -> String {
        if i == 0 && self.space_is_index0 {
            return '\u{2423}'.to_string(); // ␣ space selects index 0
        }
        let sel_i = if self.space_is_index0 { i - 1 } else { i };
        self.selkeys.get(sel_i).map(|c| c.to_string()).unwrap_or_default()
    }

    fn draw(&mut self, shm: &wl_shm::WlShm, qh: &QueueHandle<ImeState>) {
        let surface = match &self.surface {
            Some(s) => s.clone(),
            None => return,
        };

        let n = self.current_candidates.len().min(10);
        if n == 0 { return; }

        let (width, height, stride, size) = if self.vertical {
            let row_h = 28i32;
            let w = 60i32;
            let h = row_h * n as i32;
            (w, h, w * 4, (w * 4 * h) as usize)
        } else {
            let w = 400i32;
            let h = 40i32;
            (w, h, w * 4, (w * 4 * h) as usize)
        };

        let mut cairo_surface = ImageSurface::create(Format::ARgb32, width, height)
            .expect("failed to create cairo surface");
        {
            let cr = Context::new(&cairo_surface).expect("failed to create cairo context");
            cr.select_font_face("Noto Sans CJK TC", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
            cr.set_font_size(20.0);

            if self.vertical {
                let row_h = 28.0f64;
                let baseline_offset = row_h - 7.0;
                for (i, cand) in self.current_candidates.iter().take(10).enumerate() {
                    // alternate row background
                    if i % 2 == 0 {
                        cr.set_source_rgba(0.0, 0.0, 0.0, 0.85);
                    } else {
                        cr.set_source_rgba(0.1, 0.1, 0.1, 0.90);
                    }
                    cr.rectangle(0.0, i as f64 * row_h, width as f64, row_h);
                    cr.fill().ok();

                    let y = i as f64 * row_h + baseline_offset;
                    cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
                    // selkey column (left-aligned at x=5)
                    cr.move_to(5.0, y);
                    cr.show_text(&self.selkey_for(i)).ok();
                    // candidate column (left-aligned at x=24)
                    cr.move_to(24.0, y);
                    cr.show_text(cand).ok();
                }
            } else {
                cr.set_source_rgba(0.0, 0.0, 0.0, 0.85);
                cr.paint().ok();
                cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
                let mut text = String::new();
                for (i, cand) in self.current_candidates.iter().take(10).enumerate() {
                    if i > 0 { text.push(' '); }
                    text.push_str(&self.selkey_for(i));
                    text.push_str(cand);
                }
                cr.move_to(10.0, 28.0);
                cr.show_text(&text).ok();
            }
        }
        cairo_surface.flush();

        let data = cairo_surface.data().expect("failed to get cairo surface data");

        use std::io::Write;
        use std::os::unix::io::AsFd;
        let mut tmp = tempfile::tempfile().expect("failed to create tempfile");
        tmp.write_all(&data).expect("failed to write tempfile");

        let pool = shm.create_pool(tmp.as_fd(), size as i32, qh, ());
        let buffer = pool.create_buffer(
            0, width, height, stride,
            wl_shm::Format::Argb8888,
            qh, (),
        );

        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, width, height);
        surface.commit();

        // Replace prev with current; old prev is dropped here (compositor has
        // already processed the previous commit by the time we draw again).
        self._prev_buffer = Some(buffer);
        self._prev_pool = Some(pool);
    }

    pub fn show(
        &mut self,
        candidates: Vec<String>,
        compositor: Option<&wl_compositor::WlCompositor>,
        shm: Option<&wl_shm::WlShm>,
        im: Option<&zwp_input_method_v2::ZwpInputMethodV2>,
        qh: &QueueHandle<ImeState>,
    ) {
        self.current_candidates = candidates;
        self.visible = true;

        if self.popup.is_none() {
            if let (Some(c), Some(s), Some(i)) = (compositor, shm, im) {
                self.create_popup(c, s, i, qh);
            }
        } else {
            if let Some(s) = shm {
                self.draw(s, qh);
            }
        }
    }

    pub fn hide(&mut self) {
        self.visible = false;
        // Unmap the surface by attaching a null buffer instead of destroying
        // the popup object. Destroying and recreating on every hide/show causes
        // the compositor to see rapid create/destroy cycles which leave residual
        // windows and cause flickering during fast typing.
        if let Some(surface) = &self.surface {
            surface.attach(None, 0, 0);
            surface.commit();
        }
        self._prev_buffer = None;
        self._prev_pool = None;
    }

    pub fn cleanup(&mut self) {
        self._prev_buffer = None;
        self._prev_pool = None;
        if let Some(popup) = self.popup.take() {
            popup.destroy();
        }
        if let Some(surface) = self.surface.take() {
            surface.destroy();
        }
    }

}

pub struct ModePopup {
    surface: Option<wl_surface::WlSurface>,
    popup: Option<zwp_input_popup_surface_v2::ZwpInputPopupSurfaceV2>,
    _prev_buffer: Option<wl_buffer::WlBuffer>,
    _prev_pool: Option<wl_shm_pool::WlShmPool>,
}

impl ModePopup {
    pub fn new() -> Self {
        Self { surface: None, popup: None, _prev_buffer: None, _prev_pool: None }
    }

    pub fn show(
        &mut self,
        text: &str,
        compositor: Option<&wl_compositor::WlCompositor>,
        shm: Option<&wl_shm::WlShm>,
        im: Option<&zwp_input_method_v2::ZwpInputMethodV2>,
        qh: &QueueHandle<ImeState>,
    ) {
        // Create once; reuse on subsequent shows to avoid the flicker/residual caused
        // by rapid destroy-recreate cycles (same fix as CandidateWindow).
        if self.popup.is_none() {
            if let (Some(c), Some(i)) = (compositor, im) {
                let surface = c.create_surface(qh, ());
                let popup = i.get_input_popup_surface(&surface, qh, ());
                self.surface = Some(surface);
                self.popup = Some(popup);
            }
        }
        if let Some(shm) = shm {
            self.draw(text, shm, qh);
        }
    }

    fn draw(&mut self, text: &str, shm: &wl_shm::WlShm, qh: &QueueHandle<ImeState>) {
        let surface = match &self.surface {
            Some(s) => s.clone(),
            None => return,
        };

        let font_size = 20.0f64;
        let pad_x = 10.0f64;
        let pad_y = 8.0f64;

        // Measure text width with a temporary cairo surface
        let text_w = {
            let tmp = ImageSurface::create(Format::ARgb32, 1, 1).unwrap();
            let cr = Context::new(&tmp).unwrap();
            cr.select_font_face("Noto Sans CJK TC", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
            cr.set_font_size(font_size);
            cr.text_extents(text)
                .map(|e| e.width())
                .unwrap_or(font_size * text.chars().count() as f64)
        };

        let width = (text_w + pad_x * 2.0).ceil() as i32;
        let height = (font_size + pad_y * 2.0).ceil() as i32;
        let stride = width * 4;
        let size = (stride * height) as usize;

        let mut cairo_surface = ImageSurface::create(Format::ARgb32, width, height)
            .expect("failed to create cairo surface");
        {
            let cr = Context::new(&cairo_surface).unwrap();
            cr.select_font_face("Noto Sans CJK TC", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
            cr.set_font_size(font_size);

            // Background
            cr.set_source_rgba(0.18, 0.18, 0.18, 0.92);
            cr.paint().ok();

            // Text
            cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
            cr.move_to(pad_x, font_size + pad_y - 2.0);
            cr.show_text(text).ok();
        }
        cairo_surface.flush();

        let data = cairo_surface.data().expect("failed to get cairo surface data");
        let mut tmp = tempfile::tempfile().expect("failed to create tempfile");
        tmp.write_all(&data).expect("failed to write tempfile");

        let pool = shm.create_pool(tmp.as_fd(), size as i32, qh, ());
        let buffer = pool.create_buffer(0, width, height, stride, wl_shm::Format::Argb8888, qh, ());

        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, width, height);
        surface.commit();

        self._prev_buffer = Some(buffer);
        self._prev_pool = Some(pool);
    }

    pub fn hide(&mut self) {
        // Unmap by attaching null buffer — don't destroy the popup object,
        // to avoid residual windows and flickering from rapid create/destroy cycles.
        if let Some(surface) = &self.surface {
            surface.attach(None, 0, 0);
            surface.commit();
        }
        self._prev_buffer = None;
        self._prev_pool = None;
    }
}

pub struct ImeState {
    pub socket: Option<SocketClient>,
    pub im_manager: Option<zwp_input_method_manager_v2::ZwpInputMethodManagerV2>,
    pub im: Option<zwp_input_method_v2::ZwpInputMethodV2>,
    pub seat: Option<wl_seat::WlSeat>,
    pub compositor: Option<wl_compositor::WlCompositor>,
    pub shm: Option<wl_shm::WlShm>,
    pub active: bool,
    pub serial: u32,
    pub ctrl_pressed: bool,
    pub shift_pressed: bool,
    pub alt_pressed: bool,
    pub mods_locked: u32,
    pub mods_latched: u32,
    pub mods_group: u32,
    pub shift_pending: bool,
    pub composing: bool,
    pub chinese_mode: bool,
    pub keys_down: std::collections::HashSet<u32>,
    pub forwarded_keys: std::collections::HashSet<u32>,
    pub grab: Option<zwp_input_method_keyboard_grab_v2::ZwpInputMethodKeyboardGrabV2>,
    pub pending: Vec<(u32, ClientMessage)>,
    pub vk_manager: Option<ZwpVirtualKeyboardManagerV1>,
    pub vk: Option<ZwpVirtualKeyboardV1>,
    pub pending_forward: Vec<(u32, u32, u32, u32)>, // (time, key, state, mods_depressed)
    pub candidate_window: CandidateWindow,
    pub mode_popup: ModePopup,
    pub mode_popup_dismiss_at: Option<Instant>,
    pub pending_popup: Option<String>,
    pub ime_name: String,
}

impl ImeState {
    pub fn new() -> Self {
        Self {
            socket: SocketClient::connect().ok(),
            im_manager: None,
            im: None,
            seat: None,
            compositor: None,
            shm: None,
            active: false,
            serial: 0,
            ctrl_pressed: false,
            shift_pressed: false,
            alt_pressed: false,
            mods_locked: 0,
            mods_latched: 0,
            mods_group: 0,
            shift_pending: false,
            composing: false,
            keys_down: std::collections::HashSet::new(),
            forwarded_keys: std::collections::HashSet::new(),
            chinese_mode: false,
            grab: None,
            pending: Vec::new(),
            vk_manager: None,
            vk: None,
            pending_forward: Vec::new(),
            candidate_window: CandidateWindow::new(),
            mode_popup: ModePopup::new(),
            mode_popup_dismiss_at: None,
            pending_popup: None,
            ime_name: String::new(),
        }
    }

    /// Apply one decoded daemon message to the live Wayland input method.
    /// Shared by the request-response path (`SocketClient::send`) and the
    /// push-drain path (`drain_pushes`), so both update state identically.
    /// `im`/`compositor`/`shm`/`qh` are cloned out by the caller only inside
    /// `ShowCandidates`; everything else mutates disjoint fields of `self`.
    pub fn apply_response(&mut self, response: ServerMessage, qh: &QueueHandle<ImeState>) {
        match response {
            ServerMessage::Commit { text } => {
                if let Some(im) = &self.im {
                    im.commit_string(text);
                    im.commit(self.serial);
                }
                self.candidate_window.hide();
                self.composing = false;
            }
            ServerMessage::Preedit { text } => {
                self.composing = !text.is_empty();
                if let Some(im) = &self.im {
                    let len = text.len() as i32;
                    im.set_preedit_string(text, len, len);
                    im.commit(self.serial);
                }
                // Hide candidate window on preedit update (e.g. after Backspace).
                self.candidate_window.hide();
            }
            ServerMessage::Reset => {
                if self.composing {
                    if let Some(im) = &self.im {
                        im.set_preedit_string(String::new(), 0, 0);
                        im.commit(self.serial);
                    }
                }
                self.candidate_window.hide();
                self.composing = false;
            }
            ServerMessage::DeleteSurrounding { offset, nchars } => {
                let keycode = if offset < 0 { 14u32 } else { 111u32 }; // Backspace=14, Delete=111
                if let Some(vk) = &self.vk {
                    use std::time::{SystemTime, UNIX_EPOCH};
                    let t = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u32;
                    for _ in 0..nchars {
                        vk.key(t, keycode, 1); // pressed
                        vk.key(t + 1, keycode, 0); // released
                    }
                }
            }
            ServerMessage::ModeChanged { chinese } => {
                // B35 dedupe: ignore re-reporting of the mode we hold (the
                // daemon may echo our own SetChineseMode flip AND a cross-client
                // tray flip; setting `pending_popup` twice spams the popup).
                if chinese != self.chinese_mode {
                    self.chinese_mode = chinese;
                    self.pending_popup = Some(mode_popup_text(chinese, &self.ime_name));
                }
            }
            ServerMessage::ShowCandidates { candidates } => {
                if !candidates.is_empty() {
                    self.candidate_window.show(
                        candidates,
                        self.compositor.as_ref(),
                        self.shm.as_ref(),
                        self.im.as_ref(),
                        qh,
                    );
                } else {
                    self.candidate_window.hide();
                }
            }
            ServerMessage::None | ServerMessage::Reply | ServerMessage::Status { .. } | ServerMessage::EngineList { .. } => {}
            ServerMessage::Config { selkeys, space_is_index0, candidate_layout_vertical, ime_name } => {
                self.candidate_window.update_selkeys(selkeys, space_is_index0);
                self.candidate_window.update_layout(candidate_layout_vertical);
                self.ime_name = ime_name;
            }
            ServerMessage::EngineChanged { index: _, ime_name, chinese, icon: _ } => {
                self.ime_name = ime_name.clone();
                self.chinese_mode = chinese;
                // Engine switch always pops (even if mode is unchanged) to confirm.
                self.pending_popup = Some(mode_popup_text(chinese, &ime_name));
            }
        }
    }
}

/// Popup label for a zh/en flip: the IME name in Chinese mode, "EN" otherwise.
fn mode_popup_text(chinese: bool, ime_name: &str) -> String {
    if chinese {
        if ime_name.is_empty() { "中".to_string() } else { ime_name.to_string() }
    } else {
        "EN".to_string()
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for ImeState {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "wl_seat" => {
                    let seat = registry.bind::<wl_seat::WlSeat, _, _>(name, version.min(7), qh, ());
                    state.seat = Some(seat);
                }
                "zwp_input_method_manager_v2" => {
                    let mgr = registry
                        .bind::<zwp_input_method_manager_v2::ZwpInputMethodManagerV2, _, _>(
                            name,
                            1,
                            qh,
                            (),
                        );
                    state.im_manager = Some(mgr);
                }
                "zwp_virtual_keyboard_manager_v1" => {
                    let mgr = registry.bind::<ZwpVirtualKeyboardManagerV1, _, _>(name, 1, qh, ());
                    state.vk_manager = Some(mgr);
                }
                "wl_compositor" => {
                    let c = registry.bind::<wl_compositor::WlCompositor, _, _>(name, version.min(6), qh, ());
                    state.compositor = Some(c);
                }
                "wl_shm" => {
                    let s = registry.bind::<wl_shm::WlShm, _, _>(name, 1, qh, ());
                    state.shm = Some(s);
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<zwp_input_method_v2::ZwpInputMethodV2, ()> for ImeState {
    fn event(
        state: &mut Self,
        _im: &zwp_input_method_v2::ZwpInputMethodV2,
        event: zwp_input_method_v2::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            zwp_input_method_v2::Event::Activate => {
                state.active = true;
                state.composing = false;
                state.keys_down.clear();
                state.shift_pending = false;
                // Do NOT clear forwarded_keys here: a key may be held across
                // Deactivate/Activate cycles (e.g. Ctrl+F triggers focus switch),
                // and we need the release event to be forwarded correctly.
                state.pending.push((0, ClientMessage::Activate));
            }
            zwp_input_method_v2::Event::Deactivate => {
                state.active = false;
                state.keys_down.clear();
                state.shift_pending = false;
                state.pending.push((state.serial, ClientMessage::Deactivate));
                // Keep the keyboard grab active across Deactivate/Activate cycles.
                // Releasing it creates a timing window where physical key events (e.g. F2)
                // bypass the grab and may be dropped or arrive at the wrong target.
                // While inactive, the Key handler forwards everything via vk (pass-through).
            }
            zwp_input_method_v2::Event::Done => {
                // Create the grab once; it persists across Deactivate/Activate cycles.
                if state.grab.is_none() {
                    if let Some(im) = &state.im {
                        let grab = im.grab_keyboard(qh, ());
                        state.grab = Some(grab);
                    }
                }
            }
            zwp_input_method_v2::Event::Unavailable => {
                eprintln!("error: input method unavailable — another IM may already be running");
                std::process::exit(1);
            }
            _ => {}
        }
    }
}

impl Dispatch<zwp_input_method_keyboard_grab_v2::ZwpInputMethodKeyboardGrabV2, ()> for ImeState {
    fn event(
        state: &mut Self,
        _grab: &zwp_input_method_keyboard_grab_v2::ZwpInputMethodKeyboardGrabV2,
        event: zwp_input_method_keyboard_grab_v2::Event,
        _: &(),
        _: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            zwp_input_method_keyboard_grab_v2::Event::Keymap { format, fd, size } => {
                if let Some(vk) = &state.vk {
                    let fmt = match format {
                        WEnum::Value(f) => f as u32,
                        WEnum::Unknown(n) => n,
                    };
                    vk.keymap(fmt, fd.as_fd(), size);
                }
            }
            zwp_input_method_keyboard_grab_v2::Event::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
                ..
            } => {
                // OR logic: either the Modifiers event or keys_down physical tracking can set true;
                // only clear to false when both agree the key is not held. This prevents a late
                // Modifiers event from overwriting ctrl_pressed that was already set by a Key event.
                let ctrl_keys  = state.keys_down.contains(&29) || state.keys_down.contains(&97);
                let alt_keys   = state.keys_down.contains(&56) || state.keys_down.contains(&100);
                state.ctrl_pressed  = (mods_depressed & 0x4) != 0 || ctrl_keys;
                state.alt_pressed   = (mods_depressed & 0x8) != 0 || alt_keys;
                state.shift_pressed = (mods_depressed & 0x1) != 0;
                state.mods_locked   = mods_locked;
                state.mods_latched  = mods_latched;
                state.mods_group    = group;
                if let Some(vk) = &state.vk {
                    vk.modifiers(mods_depressed, mods_latched, mods_locked, group);
                }
            }
            zwp_input_method_keyboard_grab_v2::Event::Key {
                key,
                state: key_state,
                serial,
                time,
                ..
            } => {
                let pressed = key_state == WEnum::Value(wl_keyboard::KeyState::Pressed);

                if !state.active {
                    // Grab is persistent; when no text input is active all keys must be forwarded
                    // via vk so they reach the focused window (e.g. Remmina, games). This includes
                    // modifier keys (Shift/Ctrl/Alt) — the Modifiers event only updates modifier
                    // state but does not deliver key press/release events to the focused window.
                    let cur_mods = (if state.ctrl_pressed { 0x4u32 } else { 0 })
                        | (if state.alt_pressed  { 0x8u32 } else { 0 })
                        | (if state.shift_pressed { 0x1u32 } else { 0 })
                        | state.mods_locked;
                    if pressed {
                        state.forwarded_keys.insert(key);
                        state.pending_forward.push((time, key, 1, cur_mods));
                    } else if state.forwarded_keys.remove(&key) {
                        state.pending_forward.push((time, key, 0, cur_mods));
                    }
                    return;
                }

                // Update Ctrl/Alt from Key events immediately rather than waiting for the Modifiers
                // event, which arrives after Key events and may be stale within the same batch.
                match key {
                    29 | 97  => state.ctrl_pressed = pressed, // Left/Right Ctrl
                    56 | 100 => state.alt_pressed  = pressed, // Left/Right Alt
                    _ => {}
                }

                // Detect key repeat: keys_down tracks physically held keys; insert returns false
                // if the key is already present, meaning this is a repeat event.
                let is_repeat = if pressed {
                    !state.keys_down.insert(key)
                } else {
                    state.keys_down.remove(&key);
                    false
                };

                // Snapshot modifier state at event time for pending_forward. By the time the
                // batch is processed, Ctrl may already be released, so we capture it here.
                let cur_mods = (if state.ctrl_pressed { 0x4u32 } else { 0 })
                    | (if state.alt_pressed  { 0x8u32 } else { 0 })
                    | (if state.shift_pressed { 0x1u32 } else { 0 })
                    | state.mods_locked;
                let is_shift_key = key == 42 || key == 54;

                // Any non-Shift press (including repeat) cancels a pending Shift tap.
                if pressed && !is_shift_key {
                    state.shift_pending = false;
                }

                // Sticky routing: routing decision (vk vs daemon) is made at initial press and
                // reused for all repeat/release events. This ensures Ctrl+A repeats still go to
                // vk even after Ctrl is released. Shift is excluded from normal sticky routing
                // (handled by tap detection below) UNLESS it was forwarded while !active, in which
                // case its release must also be forwarded (not consumed by tap detection).
                if !is_shift_key || state.forwarded_keys.contains(&key) {
                    if !pressed || is_repeat {
                        if state.forwarded_keys.contains(&key) {
                            state.pending_forward.push((time, key, if pressed { 1 } else { 0 }, cur_mods));
                        }
                        if !pressed {
                            state.forwarded_keys.remove(&key);
                        }
                        return;
                    }
                }
                let effective_shift = state.shift_pressed && !state.ctrl_pressed && !state.alt_pressed;

                if let Some(ch) = linux_keycode_to_char(key, effective_shift) {
                    // Rule 1: Ctrl or Alt combo → forward via vk
                    let ctrl_held = state.ctrl_pressed
                        || state.keys_down.contains(&29)
                        || state.keys_down.contains(&97)
                        || (cur_mods & 0x4) != 0;
                    let alt_held = state.alt_pressed
                        || state.keys_down.contains(&56)
                        || state.keys_down.contains(&100)
                        || (cur_mods & 0x8) != 0;
                    // Ctrl+Space → toggle Chinese mode (exception to Rule 1)
                    if ctrl_held && ch == ' ' && pressed && !is_repeat {
                        state.chinese_mode = !state.chinese_mode;
                        state.pending.push((serial, ClientMessage::SetChineseMode { chinese: state.chinese_mode }));
                        // Cancel queued Ctrl forward so the app never sees it.
                        // Forwarding Ctrl to the app causes cursor-rectangle updates that
                        // reposition the mode popup to an invisible location.
                        state.pending_forward.retain(|(_, k, _, _)| *k != 29 && *k != 97);
                        state.forwarded_keys.remove(&29);
                        state.forwarded_keys.remove(&97);
                        return;
                    }
                    // Ctrl+Shift → cycle engines
                    if ctrl_held && is_shift_key {
                        if pressed && !is_repeat {
                            state.pending.push((serial, ClientMessage::NextEngine));
                        }
                        state.shift_pending = false;
                        // Cancel queued Ctrl forward for the same reason as Ctrl+Space.
                        state.pending_forward.retain(|(_, k, _, _)| *k != 29 && *k != 97);
                        state.forwarded_keys.remove(&29);
                        state.forwarded_keys.remove(&97);
                        return;
                    }
                    if ctrl_held || alt_held {
                        state.forwarded_keys.insert(key);
                        state.pending_forward.push((time, key, 1, cur_mods));
                        return;
                    }

                    // Rule 2: Shift key itself → tap detection
                    if is_shift_key {
                        if pressed {
                            if is_repeat {
                                state.shift_pending = false;
                            } else {
                                state.shift_pending = true;
                            }
                        } else if state.shift_pending {
                            state.pending.push((serial, ClientMessage::KeyEvent {
                                key: '\x00',
                                modifiers: Modifiers { ctrl: false, shift: true, alt: false },
                            }));
                            state.shift_pending = false;
                        }
                        return;
                    }

                    // Rule 3: English mode → forward via vk
                    if !state.chinese_mode {
                        state.forwarded_keys.insert(key);
                        state.pending_forward.push((time, key, 1, cur_mods));
                        return;
                    }

                    // Rule 4: Chinese mode
                    // PgUp/PgDn only sent to daemon when candidates are showing
                    if ch == '\x0b' {
                        state.pending.push((serial, ClientMessage::PageUp));
                        return;
                    }
                    if ch == '\x0c' {
                        state.pending.push((serial, ClientMessage::PageDown));
                        return;
                    }
                    let is_control_key = matches!(ch, '\x08' | '\n' | '\x1b' | '\x7f' | ' ');
                    let send_to_daemon = if is_control_key {
                        state.composing
                    } else {
                        matches!(ch,
                            'a'..='z' | '0'..='9' |
                            '=' | '\'' | '[' | ']' | '-' | '\\' | '"' | '{' | '}' | '_' |
                            '.' | ',' | '/' | ';' | '`'
                        )
                    };

                    if send_to_daemon {
                        state.pending.push((serial, ClientMessage::KeyEvent {
                            key: ch,
                            // Carry the real shift state: the daemon's PIME branch
                            // (Shift+printable → commit literal) relies on it.
                            modifiers: Modifiers { ctrl: false, shift: effective_shift, alt: false },
                        }));
                    } else {
                        state.forwarded_keys.insert(key);
                        state.pending_forward.push((time, key, 1, cur_mods));
                    }
                } else {
                    // Unmapped key (arrows, Tab, Home, End, Caps, etc.) → forward via vk
                    state.forwarded_keys.insert(key);
                    state.pending_forward.push((time, key, if pressed { 1 } else { 0 }, cur_mods));
                }
            }
            _ => {}
        }
    }
}

delegate_noop!(ImeState: ignore wl_seat::WlSeat);
delegate_noop!(ImeState: ignore zwp_input_method_manager_v2::ZwpInputMethodManagerV2);
delegate_noop!(ImeState: ignore ZwpVirtualKeyboardManagerV1);
delegate_noop!(ImeState: ignore ZwpVirtualKeyboardV1);
delegate_noop!(ImeState: ignore wl_compositor::WlCompositor);
delegate_noop!(ImeState: ignore wl_shm::WlShm);
delegate_noop!(ImeState: ignore wl_shm_pool::WlShmPool);
delegate_noop!(ImeState: ignore wl_buffer::WlBuffer);
delegate_noop!(ImeState: ignore wl_surface::WlSurface);
delegate_noop!(ImeState: ignore zwp_input_popup_surface_v2::ZwpInputPopupSurfaceV2);

fn linux_keycode_to_char(keycode: u32, shift: bool) -> Option<char> {
    let ch = if shift {
        match keycode {
            2  => '!', 3  => '@', 4  => '#', 5  => '$', 6  => '%',
            7  => '^', 8  => '&', 9  => '*', 10 => '(', 11 => ')',
            12 => '_', 13 => '+', 26 => '{', 27 => '}', 39 => ':',
            40 => '"', 41 => '~', 43 => '|', 51 => '<', 52 => '>',
            53 => '?',
            16 => 'Q', 17 => 'W', 18 => 'E', 19 => 'R', 20 => 'T',
            21 => 'Y', 22 => 'U', 23 => 'I', 24 => 'O', 25 => 'P',
            30 => 'A', 31 => 'S', 32 => 'D', 33 => 'F', 34 => 'G',
            35 => 'H', 36 => 'J', 37 => 'K', 38 => 'L',
            44 => 'Z', 45 => 'X', 46 => 'C', 47 => 'V', 48 => 'B',
            49 => 'N', 50 => 'M',
            57 => ' ', 14 => '\x08',   // Backspace
            28 => '\n',      // Enter
            111 => '\x7f',  // Delete
            104 => '\x0b',  // PgUp
            109 => '\x0c',  // PgDn
            1  => '\x1b', 42 | 54 => '\x00',
            _ => return None,
        }
    } else {
        match keycode {
            2  => '1', 3  => '2', 4  => '3', 5  => '4', 6  => '5',
            7  => '6', 8  => '7', 9  => '8', 10 => '9', 11 => '0',
            12 => '-', 13 => '=', 26 => '[', 27 => ']', 39 => ';',
            40 => '\'', 41 => '`', 43 => '\\', 51 => ',', 52 => '.',
            53 => '/',
            16 => 'q', 17 => 'w', 18 => 'e', 19 => 'r', 20 => 't',
            21 => 'y', 22 => 'u', 23 => 'i', 24 => 'o', 25 => 'p',
            30 => 'a', 31 => 's', 32 => 'd', 33 => 'f', 34 => 'g',
            35 => 'h', 36 => 'j', 37 => 'k', 38 => 'l',
            44 => 'z', 45 => 'x', 46 => 'c', 47 => 'v', 48 => 'b',
            49 => 'n', 50 => 'm',
            57 => ' ', 14 => '\x08',   // Backspace
            28 => '\n',      // Enter
            111 => '\x7f',  // Delete
            104 => '\x0b',  // PgUp
            109 => '\x0c',  // PgDn
            1  => '\x1b', 42 | 54 => '\x00',
            _ => return None,
        }
    };
    Some(ch)
}

/// Write end of the self-pipe used to wake the main loop from a signal
/// handler (set once in `run()`). Async-signal-safe design: the handler only
/// writes one byte; all shutdown logic runs in the main loop.
static SHUTDOWN_PIPE_WR: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);

/// SIGTERM/SIGINT handler (KI#2 restart key flood). While this process holds
/// the keyboard grab, physical key events are routed here instead of the
/// focused window; if the process dies while keys are still held, the
/// compositor replays them into the window on grab release (key flood). The
/// handler therefore only flags the main loop, which keeps the grab active
/// and waits (bounded) for every held key to be released before exiting.
/// `write()` is the only async-signal-safe call used here.
extern "C" fn on_shutdown_signal(_sig: libc::c_int) {
    let fd = SHUTDOWN_PIPE_WR.load(std::sync::atomic::Ordering::Relaxed);
    if fd >= 0 {
        let byte: u8 = 1;
        unsafe {
            libc::write(fd, &byte as *const u8 as *const libc::c_void, 1);
        }
    }
}

pub fn run() -> anyhow::Result<()> {
    let conn = Connection::connect_to_env()?;
    let mut event_queue = conn.new_event_queue();
    let qh = event_queue.handle();

    let display = conn.display();
    display.get_registry(&qh, ());

    let mut state = ImeState::new();

    event_queue.roundtrip(&mut state)?;

    let seat = state
        .seat
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("wl_seat not found"))?
        .clone();
    let im_manager = state
        .im_manager
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("zwp_input_method_manager_v2 not found"))?
        .clone();

    let im = im_manager.get_input_method(&seat, &qh, ());
    state.im = Some(im);

    if let Some(vk_manager) = &state.vk_manager {
        let vk = vk_manager.create_virtual_keyboard(&seat, &qh, ());
        state.vk = Some(vk);
    } else {
        eprintln!("warning: zwp_virtual_keyboard_manager_v1 not found; unmapped keys will be dropped");
    }

    event_queue.roundtrip(&mut state)?;

    eprintln!("hukiime wayland running");
    // Clear any stale state from previous instance
    state.pending.clear();
    state.pending_forward.clear();
    state.forwarded_keys.clear();
    state.keys_down.clear();

    // KI#2: self-pipe + SIGTERM/SIGINT handlers for graceful shutdown. On
    // signal the loop keeps the keyboard grab active and waits (up to 3 s)
    // for all physically held keys to be released, so `systemctl restart`
    // can no longer replay held-key events into the focused window. If
    // pipe2 fails we keep the default disposition (instant death, old
    // behavior) rather than a half-wired handler.
    let mut shutdown_pipe: i32 = -1;
    let mut pipe_fds = [0i32; 2];
    if unsafe { libc::pipe2(pipe_fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) } == 0 {
        shutdown_pipe = pipe_fds[0];
        unsafe {
            SHUTDOWN_PIPE_WR.store(pipe_fds[1], std::sync::atomic::Ordering::Relaxed);
            libc::signal(libc::SIGTERM, on_shutdown_signal as *const () as usize);
            libc::signal(libc::SIGINT, on_shutdown_signal as *const () as usize);
        }
    }
    let mut shutdown_requested = false;
    let mut shutdown_deadline: Option<Instant> = None;

    loop {
        // When mode popup is active, dispatch with a timeout so we can dismiss
        // it after 1 second even with no incoming Wayland events.
        event_queue.dispatch_pending(&mut state)?;

        // B35: poll (a) the Wayland connection fd (if a read guard can be
        // prepared) and (b) the daemon socket, so a server-initiated push
        // (e.g. a ModeChanged the daemon sent because the tray flipped the
        // shared mode) wakes this loop even when no Wayland event is queued.
        let mut timeout_ms: i32 = if state.pending_popup.is_some() {
            500
        } else {
            match state.mode_popup_dismiss_at {
                Some(dismiss_at) => {
                    let now = Instant::now();
                    if now >= dismiss_at {
                        0
                    } else {
                        (dismiss_at - now).as_millis().min(i32::MAX as u128) as i32
                    }
                }
                None => -1,
            }
        };
        // While shutting down, keep the poll bounded so the grace deadline
        // below is honored even when no Wayland events arrive.
        if shutdown_requested && (timeout_ms < 0 || timeout_ms > 200) {
            timeout_ms = 200;
        }
        // Descriptor [0] is the Wayland connection fd (-1 when no read guard),
        // [1] is the daemon socket, [2] is the shutdown self-pipe. Per POSIX,
        // a pollfd with fd == -1 is ignored and reports revents = 0, so
        // poll'ing all three unconditionally is safe. The read guard must stay
        // alive for as long as we hold its fd.
        let sock_fd: i32 = match &state.socket {
            Some(s) => s.reader_fd(),
            None => -1,
        };
        let guard = event_queue.prepare_read();
        let wl_fd = guard.as_ref().map(|g| g.connection_fd().as_raw_fd()).unwrap_or(-1);
        let mut pfds = [
            libc::pollfd { fd: wl_fd, events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: sock_fd, events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: shutdown_pipe, events: libc::POLLIN, revents: 0 },
        ];
        unsafe { libc::poll(pfds.as_mut_ptr(), 3, timeout_ms); }
        let wl_revents = pfds[0].revents;
        let sock_revents = pfds[1].revents;
        let shutdown_revents = pfds[2].revents;
        // A signal byte woke us: arm the shutdown grace period.
        if shutdown_revents & libc::POLLIN != 0 {
            // Drain the self-pipe (non-blocking); any further bytes are
            // redundant.
            let mut buf = [0u8; 256];
            loop {
                let n = unsafe {
                    libc::read(shutdown_pipe, buf.as_mut_ptr() as *mut libc::c_void, buf.len())
                };
                if n <= 0 {
                    break;
                }
            }
            if !shutdown_requested {
                eprintln!("hukiime wayland: shutdown requested; waiting for held keys to be released");
                shutdown_requested = true;
                shutdown_deadline = Some(Instant::now() + std::time::Duration::from_millis(3000));
            }
        }
        // Dispatch Wayland events if any arrived.
        if let Some(g) = guard {
            if wl_revents & libc::POLLIN != 0 {
                let _ = g.read();
            }
        }
        // Drain any daemon push before the second dispatch so state is current
        // when pending Wayland events (e.g. a focus change queued alongside)
        // are processed in that second dispatch.
        if sock_revents & libc::POLLIN != 0 {
            if let Some(socket) = &mut state.socket {
                let pushes = socket.drain_pushes();
                let qh = event_queue.handle();
                for resp in pushes {
                    state.apply_response(resp, &qh);
                }
            }
        }
        event_queue.dispatch_pending(&mut state)?;
        event_queue.flush()?;

        // Dismiss mode popup when its timer expires
        if let Some(dismiss_at) = state.mode_popup_dismiss_at {
            if Instant::now() >= dismiss_at {
                state.mode_popup.hide();
                state.mode_popup_dismiss_at = None;
            }
        }

        let pending: Vec<(u32, ClientMessage)> = state.pending.drain(..).collect();
        let compositor_clone = state.compositor.clone();
        let shm_clone = state.shm.clone();
        let im_clone = state.im.clone();
        let qh = event_queue.handle();
        for (_serial, msg) in pending {
            if state.socket.is_none() {
                state.socket = SocketClient::connect().ok();
            }
            let responses = if let Some(socket) = &mut state.socket {
                socket.send(msg)
            } else {
                vec![]
            };
            for response in responses {
                state.apply_response(response, &qh);
            }
        }

        // Show deferred mode popup once Ctrl is released.
        // We defer because zwp_input_popup_surface_v2 is positioned by the compositor
        // using the text input cursor rectangle, which may be (0,0,0,0) while Ctrl is held.
        if state.pending_popup.is_some() && !state.ctrl_pressed {
            let text = state.pending_popup.take().unwrap();
            state.mode_popup.show(&text, compositor_clone.as_ref(), shm_clone.as_ref(), im_clone.as_ref(), &qh);
            state.mode_popup_dismiss_at = Some(Instant::now() + std::time::Duration::from_millis(400));
        }

        // Forward keys via vk. Set the modifier state captured at event time before each key,
        // since Ctrl may already be released by the time this batch runs.
        let pending_forward: Vec<(u32, u32, u32, u32)> = state.pending_forward.drain(..).collect();
        for (time, key, key_state, mods) in &pending_forward {
            if let Some(vk) = &state.vk {
                vk.modifiers(*mods, 0, 0, 0);
                vk.key(*time, *key, *key_state);
            }
        }
        // Restore current modifier state after the batch.
        if !pending_forward.is_empty() {
            if let Some(vk) = &state.vk {
                let cur_mods = (if state.ctrl_pressed { 0x4u32 } else { 0 })
                    | (if state.alt_pressed { 0x8u32 } else { 0 })
                    | (if state.shift_pressed { 0x1u32 } else { 0 });
                vk.modifiers(cur_mods, state.mods_latched, state.mods_locked, state.mods_group);
            }
        }

        event_queue.flush()?;

        // KI#2: exit only once no physically held key remains (or the grace
        // deadline is hit), so releasing the grab at exit cannot make the
        // compositor replay held-key presses/repeats into the focused window.
        // Everything read this iteration is already processed, so breaking
        // here loses no key event.
        if shutdown_requested {
            if state.keys_down.is_empty() {
                eprintln!("hukiime wayland: clean shutdown (no keys held)");
                break;
            }
            if let Some(deadline) = shutdown_deadline {
                if Instant::now() >= deadline {
                    eprintln!(
                        "hukiime wayland: shutdown deadline reached with {} key(s) still held; releasing grab",
                        state.keys_down.len()
                    );
                    break;
                }
            }
        }
    }

    // Release the keyboard grab explicitly (`release` is also the destructor
    // for the grab object) and round-trip, so the compositor has processed
    // the release (and restored normal key routing) before this process
    // exits. Dropping the proxy on exit would do the same a few milliseconds
    // later, with a small race window in between.
    if let Some(grab) = state.grab.take() {
        grab.release();
    }
    event_queue.roundtrip(&mut state)?;
    Ok(())
}

// ── Tests ─────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, Write};
    use std::os::unix::net::UnixStream;

    // ── linux_keycode_to_char: evdev codes, no -8 shift (KI: note 7) ──────

    #[test]
    fn keycode_maps_letters_digits_and_symbols() {
        assert_eq!(linux_keycode_to_char(30, false), Some('a'));
        assert_eq!(linux_keycode_to_char(35, false), Some('h'));
        assert_eq!(linux_keycode_to_char(11, false), Some('0'));
        assert_eq!(linux_keycode_to_char(13, false), Some('='));
        assert_eq!(linux_keycode_to_char(40, false), Some('\''));
        assert_eq!(linux_keycode_to_char(12, false), Some('-'));
    }

    #[test]
    fn keycode_maps_shifted_layer() {
        assert_eq!(linux_keycode_to_char(30, true), Some('A'));
        assert_eq!(linux_keycode_to_char(11, true), Some(')'));
        assert_eq!(linux_keycode_to_char(12, true), Some('_'));
        assert_eq!(linux_keycode_to_char(13, true), Some('+'));
        assert_eq!(linux_keycode_to_char(26, true), Some('{'));
        assert_eq!(linux_keycode_to_char(40, true), Some('"'));
        assert_eq!(linux_keycode_to_char(53, true), Some('?'));
    }

    #[test]
    fn keycode_maps_control_keys_both_layers() {
        for shift in [false, true] {
            assert_eq!(linux_keycode_to_char(14, shift), Some('\x08')); // Backspace
            assert_eq!(linux_keycode_to_char(28, shift), Some('\n'));   // Enter
            assert_eq!(linux_keycode_to_char(111, shift), Some('\x7f')); // Delete
            assert_eq!(linux_keycode_to_char(104, shift), Some('\x0b')); // PgUp
            assert_eq!(linux_keycode_to_char(109, shift), Some('\x0c')); // PgDn
            assert_eq!(linux_keycode_to_char(1, shift), Some('\x1b'));  // ESC
            assert_eq!(linux_keycode_to_char(57, shift), Some(' '));    // Space
            // Lone Shift -> NUL sentinel (mode toggle, B8)
            assert_eq!(linux_keycode_to_char(42, shift), Some('\x00'));
            assert_eq!(linux_keycode_to_char(54, shift), Some('\x00'));
        }
    }

    #[test]
    fn keycode_unmapped_keys_return_none() {
        assert_eq!(linux_keycode_to_char(56, false), None);  // Alt_L
        assert_eq!(linux_keycode_to_char(29, false), None);  // Ctrl_L
        assert_eq!(linux_keycode_to_char(999, true), None);
    }

    // ── CandidateWindow::selkey_for — label math (B34/B33 parity) ─────────

    fn window_with(selkeys: &str, space0: bool) -> CandidateWindow {
        let mut w = CandidateWindow::new();
        w.update_selkeys(selkeys.chars().collect(), space0);
        w
    }

    #[test]
    fn selkey_for_space_index0_shifts_labels() {
        let w = window_with("'[]", true);
        assert_eq!(w.selkey_for(0), "\u{2423}"); // ␣ on slot 0
        assert_eq!(w.selkey_for(1), "'");
        assert_eq!(w.selkey_for(3), "]");
        assert_eq!(w.selkey_for(4), ""); // no 4th selkey
    }

    #[test]
    fn selkey_for_without_space_index0_uses_plain_labels() {
        let w = window_with("'[]", false);
        assert_eq!(w.selkey_for(0), "'");
        assert_eq!(w.selkey_for(2), "]");
        assert_eq!(w.selkey_for(3), "");
    }

    // ── mode_popup_text (B20/B35 popup label rule) ────────────────────────

    #[test]
    fn mode_popup_text_labels() {
        assert_eq!(mode_popup_text(true, "易(3)"), "易(3)");
        assert_eq!(mode_popup_text(true, ""), "中");
        assert_eq!(mode_popup_text(false, "易(3)"), "EN");
        assert_eq!(mode_popup_text(false, ""), "EN");
    }

    // ── SocketClient batch protocol (B36) — offline over socketpair ───────
    //
    // Built directly from UnixStream::pair: end A is held by the client
    // (writer + reader share it, exactly like connect()), end B is the fake
    // daemon. No daemon, no environment dependency.

    const REPLY: &str = r#"{"type":"reply"}"#;
    const NONE: &str = r#"{"type":"none"}"#;
    const PUSH_MODE: &str = r#"{"type":"mode_changed","chinese":true}"#;
    const COMMIT_A: &str = r#"{"type":"commit","text":"a"}"#;

    fn pair_client() -> (SocketClient, UnixStream) {
        let (a, b) = UnixStream::pair().unwrap();
        let client = SocketClient {
            writer: a.try_clone().unwrap(),
            reader: std::io::BufReader::new(a),
        };
        (client, b)
    }

    fn fake_write(fake: &mut UnixStream, lines: &[&str]) {
        for l in lines {
            writeln!(fake, "{l}").unwrap();
        }
        fake.flush().unwrap();
    }

    #[test]
    fn read_batch_consumes_none_terminator() {
        let (mut client, mut fake) = pair_client();
        fake_write(&mut fake, &[REPLY, COMMIT_A, NONE]);
        let (first, body) = client.read_batch();
        assert!(matches!(first, Some(ServerMessage::Reply)));
        assert_eq!(body.len(), 1);
        // The `None` sentinel was consumed and not returned.
        assert!(matches!(body[0], ServerMessage::Commit { .. }));
    }

    #[test]
    fn read_reply_skips_push_batches_and_stops_at_reply() {
        // B36 core: a push batch standing in front of the real reply must be
        // applied and then skipped — never taken as the answer.
        let (mut client, mut fake) = pair_client();
        fake_write(&mut fake, &[PUSH_MODE, NONE, REPLY, COMMIT_A, NONE]);
        let msgs = client.read_reply();
        assert_eq!(msgs.len(), 2, "push first, then the reply payload");
        assert!(matches!(msgs[0], ServerMessage::ModeChanged { chinese: true }));
        assert!(matches!(msgs[1], ServerMessage::Commit { .. }));
    }

    #[test]
    fn read_reply_never_returns_the_reply_marker() {
        let (mut client, mut fake) = pair_client();
        fake_write(&mut fake, &[REPLY, NONE]);
        assert!(client.read_reply().is_empty());
    }

    #[test]
    fn read_reply_returns_partial_on_eof() {
        let (mut client, mut fake) = pair_client();
        // Reply batch cut short by a daemon crash (no None terminator).
        writeln!(fake, "{REPLY}").unwrap();
        writeln!(fake, "{COMMIT_A}").unwrap();
        fake.flush().unwrap();
        drop(fake);
        let msgs = client.read_reply();
        assert_eq!(msgs.len(), 1);
    }

    #[test]
    fn read_body_skips_unparsable_lines() {
        let (mut client, mut fake) = pair_client();
        fake_write(&mut fake, &[REPLY, "not json", COMMIT_A, NONE]);
        let msgs = client.read_reply();
        assert_eq!(msgs.len(), 1, "garbage line dropped, valid line kept");
    }

    #[test]
    fn drain_pushes_returns_empty_without_pending_data() {
        let (mut client, _fake) = pair_client();
        // poll(fd, 0) gate: must return at once, never block.
        assert!(client.drain_pushes().is_empty());
    }

    #[test]
    fn drain_pushes_reads_queued_push_batches_then_stops() {
        let (mut client, mut fake) = pair_client();
        fake_write(&mut fake, &[PUSH_MODE, NONE, COMMIT_A, NONE]);
        let msgs = client.drain_pushes();
        assert_eq!(msgs.len(), 2, "both push batches drained in order");
        assert!(matches!(msgs[0], ServerMessage::ModeChanged { .. }));
        assert!(matches!(msgs[1], ServerMessage::Commit { .. }));
        // Second drain: socket is empty again.
        assert!(client.drain_pushes().is_empty());
    }

    #[test]
    fn send_round_trips_request_and_reply() {
        // Pre-queue the answer, then send(): the request line must reach the
        // fake daemon and the pre-queued reply batch must come back.
        let (mut client, mut fake) = pair_client();
        fake_write(&mut fake, &[REPLY, COMMIT_A, NONE]);
        let msgs = client.send(ClientMessage::KeyEvent {
            key: 'a',
            modifiers: Modifiers::default(),
        });
        assert_eq!(msgs.len(), 1);
        let mut req = String::new();
        std::io::BufReader::new(&mut fake).read_line(&mut req).unwrap();
        let parsed: ClientMessage = serde_json::from_str(req.trim()).unwrap();
        assert!(matches!(parsed, ClientMessage::KeyEvent { key: 'a', .. }));
    }
}
