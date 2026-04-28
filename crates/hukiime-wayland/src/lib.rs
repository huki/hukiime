pub mod text_input_v3 {
    use wayland_backend;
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
use std::os::unix::net::UnixStream;
use virtual_keyboard_v1::{
    zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1,
    zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
};
use wayland_client::{
    delegate_noop,
    protocol::{wl_compositor, wl_keyboard, wl_registry, wl_seat, wl_shm},
    Connection, Dispatch, QueueHandle, WEnum,
};

use std::cell::RefCell;
use std::rc::Rc;

pub struct SocketClient {
    writer: UnixStream,
    reader: BufReader<UnixStream>,
}

impl SocketClient {
    pub fn connect() -> anyhow::Result<Self> {
        let path = socket_path();
        let stream = UnixStream::connect(&path)?;
        stream.set_read_timeout(Some(std::time::Duration::from_millis(10)))?;
        let reader = BufReader::new(stream.try_clone()?);
        Ok(Self {
            writer: stream,
            reader,
        })
    }

    pub fn send(&mut self, msg: ClientMessage) -> Vec<ServerMessage> {
        let json = match serde_json::to_string(&msg) {
            Ok(j) => j,
            Err(_) => return vec![],
        };
        if writeln!(self.writer, "{}", json).is_err() {
            return vec![];
        }
        let _ = self.writer.flush();
        let mut responses = Vec::new();
        loop {
            let mut line = String::new();
            match self.reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if let Ok(resp) = serde_json::from_str::<ServerMessage>(trimmed) {
                        responses.push(resp);
                    }
                }
            }
        }
        responses
    }
}

pub(crate) struct CandidateWindow {
    current_candidates: Vec<String>,
    visible: bool,
    surface: Option<wl_surface::WlSurface>,
    popup: Option<zwp_input_popup_surface_v2::ZwpInputPopupSurfaceV2>,
    selkeys: Vec<char>,
    space_is_index0: bool,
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
        }
    }
    pub fn update_selkeys(&mut self, selkeys: Vec<char>, space_is_index0: bool) {
        self.selkeys = selkeys;
        self.space_is_index0 = space_is_index0;
    }
    const SELKEYS: [&'static str; 9] = ["'", "[", "]", "-", "\\", "\"", "{", "}", "_"];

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

    fn draw(&mut self, shm: &wl_shm::WlShm, qh: &QueueHandle<ImeState>) {
        let surface = match &self.surface {
            Some(s) => s.clone(),
            None => return,
        };

        let mut text = String::new();
        for (i, cand) in self.current_candidates.iter().take(10).enumerate() {
            if i > 0 { text.push(' '); }
            if i == 0 && self.space_is_index0 {
                text.push('\u{2423}'); // space selects index 0
            } else if i == 0 && !self.space_is_index0 {
                if let Some(sel) = self.selkeys.get(0) {
                    text.push(*sel);
                }
            } else if let Some(sel) = self.selkeys.get(if self.space_is_index0 { i - 1 } else { i }) {
                text.push(*sel);
            }
            text.push_str(cand);
        }

        let (width, height) = (400i32, 40i32);
        let stride = width * 4;
        let size = (stride * height) as usize;

        let mut cairo_surface = ImageSurface::create(Format::ARgb32, width, height)
            .expect("failed to create cairo surface");
        {
            let cr = Context::new(&cairo_surface).expect("failed to create cairo context");
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.85);
            cr.paint().ok();
            cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
            cr.select_font_face("Noto Sans CJK TC", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
            cr.set_font_size(20.0);
            cr.move_to(10.0, 28.0);
            cr.show_text(&text).ok();
        }
        cairo_surface.flush();

        let data = cairo_surface.data().expect("無法取得 cairo data");

        use std::os::unix::io::AsFd;
        use std::io::Write;
        let mut tmp = tempfile::tempfile().expect("無法建 tempfile");
        tmp.write_all(&data).expect("寫入 tempfile 失敗");

        let pool = shm.create_pool(tmp.as_fd(), size as i32, qh, ());
        let buffer = pool.create_buffer(
            0, width, height, stride,
            wl_shm::Format::Argb8888,
            qh, (),
        );

        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, width, height);
        surface.commit();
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
        self.print_log();

        if self.popup.is_none() {
            // 第一次：建 popup + 畫
            if let (Some(c), Some(s), Some(i)) = (compositor, shm, im) {
                self.create_popup(c, s, i, qh);
            }
        } else {
            // 已存在：重畫
            if let Some(s) = shm {
                self.draw(s, qh);
            }
        }
    }

    pub fn hide(&mut self) {
        self.visible = false;
        if let Some(popup) = self.popup.take() {
            popup.destroy();
        }
        if let Some(surface) = self.surface.take() {
            surface.destroy();
        }
    }

    fn print_log(&self) {
        if !self.visible || self.current_candidates.is_empty() {
            return;
        }
        let mut text = String::new();
        for (i, cand) in self.current_candidates.iter().take(10).enumerate() {
            if i > 0 {
                text.push(' ');
            }
            if i == 0 && self.space_is_index0 {
                text.push_str("\u{2423}");
            } else if i == 0 && !self.space_is_index0 {
                if let Some(sel) = self.selkeys.get(0) { text.push(*sel); }
            } else if let Some(sel) = self.selkeys.get(if self.space_is_index0 { i - 1 } else { i }) {
                text.push(*sel);
            }
            text.push_str(cand);
        }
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
    pub mods_locked: u32,   // caps lock etc.
    pub mods_latched: u32,
    pub mods_group: u32,
    pub shift_pending: bool, // Shift 按下但尚未確認是 tap 還是 modifier
    pub composing: bool,  // 是否正在組字（有 buffer）
    pub chinese_mode: bool, // 中文模式
    pub keys_down: std::collections::HashSet<u32>, // 偵測 key repeat 用
    pub forwarded_keys: std::collections::HashSet<u32>, // 記錄哪些鍵在初始 press 時走 vk 路徑
    pub grab: Option<zwp_input_method_keyboard_grab_v2::ZwpInputMethodKeyboardGrabV2>,
    pub pending: Vec<(u32, ClientMessage)>,
    pub vk_manager: Option<ZwpVirtualKeyboardManagerV1>,
    pub vk: Option<ZwpVirtualKeyboardV1>,
    pub pending_forward: Vec<(u32, u32, u32, u32)>, // (time, key, state, mods_depressed)
    // === 新增（候選字視窗）===
    pub candidate_window: CandidateWindow,
}

impl ImeState {
    pub fn switching_chinese_mode(&self) -> bool {
        // 從 socket 的 ModeChanged 更新，預設 true
        self.chinese_mode
    }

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
        }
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
                eprintln!("=== Activate ===");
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
                eprintln!("=== Deactivate ===");
                state.active = false;
                state.keys_down.clear();
                // forwarded_keys is cleared on next Activate, not here
                // (clearing here causes key repeats after focus switch to miss sticky routing)
                state.shift_pending = false;
                state
                    .pending
                    .push((state.serial, ClientMessage::Deactivate));
                if let Some(grab) = state.grab.take() {
                    grab.release();
                }
            }
            zwp_input_method_v2::Event::Done => {
                eprintln!("=== Done active={} ===", state.active);
                if state.active && state.grab.is_none() {
                    if let Some(im) = &state.im {
                        eprintln!("建立 keyboard grab");
                        let grab = im.grab_keyboard(qh, ());
                        state.grab = Some(grab);
                    }
                }
            }
            zwp_input_method_v2::Event::Unavailable => {
                eprintln!("輸入法介面不可用，可能已有其他輸入法在運行");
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
                // 用 OR 邏輯：Modifiers 事件 OR keys_down 實體按鍵追蹤都可以設 true，
                // 但只有兩者都同意「沒按」時才清 false。
                // 防止 Modifiers 事件時序偏移把 ctrl_pressed 蓋掉。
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
                    return;
                }

                // 修正 1：Ctrl/Alt 狀態從 Key 事件立即更新，不等 Modifiers 事件。
                // Modifiers 事件在 Key 事件之後才到，若兩者在同一個 blocking_dispatch 批次，
                // ctrl_pressed 會是舊值，導致 Ctrl+V 等組合鍵被誤判。
                match key {
                    29 | 97  => state.ctrl_pressed = pressed, // Left/Right Ctrl
                    56 | 100 => state.alt_pressed  = pressed, // Left/Right Alt
                    _ => {}
                }

                // 修正 2：Key repeat 偵測。
                // 鍵盤連按產生大量 Pressed 事件，若每個都送 daemon 會造成 socket 堆積。
                // 用 keys_down 記錄目前物理按下的鍵，insert 回傳 false 代表已存在 → repeat。
                let is_repeat = if pressed {
                    !state.keys_down.insert(key)
                } else {
                    state.keys_down.remove(&key);
                    false
                };

                // 修正 4：捕捉此刻的 modifier 狀態，存入 pending_forward。
                // pending_forward 是延遲批次處理，處理時 Ctrl 可能已放開，
                // 所以在 Key 事件當下把 mods snapshot 起來。
                let cur_mods = (if state.ctrl_pressed { 0x4u32 } else { 0 })
                    | (if state.alt_pressed  { 0x8u32 } else { 0 })
                    | (if state.shift_pressed { 0x1u32 } else { 0 })
                    | state.mods_locked;
                let is_shift_key = key == 42 || key == 54;

                // Shift tap detection：其他鍵任何事件（含 repeat）都取消 pending
                if pressed && !is_shift_key {
                    state.shift_pending = false;
                }

                // ── 黏著路由（sticky routing）──────────────────────────────
                // 按鍵在初始 press 時決定走 vk 還是 daemon；後續 repeat/release 沿用同一決定。
                // 這樣就算 Ctrl 先放開，A 的 repeat 仍然走 vk，不會漏送 daemon。
                // Shift 鍵排除在外（由下面的 tap detection 處理）。
                if !is_shift_key {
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
                // ── 以下只有 initial press（且非 Shift 鍵的 repeat 已提前 return）──

                let effective_shift = state.shift_pressed && !state.ctrl_pressed && !state.alt_pressed;

                if let Some(ch) = linux_keycode_to_char(key, effective_shift) {
                    // 規則 1：Ctrl 或 Alt 組合鍵 → 走 vk（含 repeat/release 由 forwarded_keys 處理）
                    let ctrl_held = state.ctrl_pressed
                        || state.keys_down.contains(&29)
                        || state.keys_down.contains(&97)
                        || (cur_mods & 0x4) != 0;
                    let alt_held = state.alt_pressed
                        || state.keys_down.contains(&56)
                        || state.keys_down.contains(&100)
                        || (cur_mods & 0x8) != 0;
                    if ctrl_held || alt_held {
                        state.forwarded_keys.insert(key);
                        state.pending_forward.push((time, key, 1, cur_mods));
                        return;
                    }

                    // 規則 2：Shift 鍵本身 → tap detection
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

                    // 規則 3：英文模式 → 走 vk
                    if !state.switching_chinese_mode() {
                        state.forwarded_keys.insert(key);
                        state.pending_forward.push((time, key, 1, cur_mods));
                        return;
                    }

                    // 規則 4：中文模式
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
                        // 不加入 forwarded_keys → repeat/release 靜默
                        state.pending.push((serial, ClientMessage::KeyEvent {
                            key: ch,
                            modifiers: Modifiers { ctrl: false, shift: false, alt: false },
                        }));
                    } else {
                        state.forwarded_keys.insert(key);
                        state.pending_forward.push((time, key, 1, cur_mods));
                    }
                } else {
                    // 未映射的鍵（Ctrl/Alt/方向鍵/Tab/Home/End/Caps 等）→ 走 vk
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
        .ok_or_else(|| anyhow::anyhow!("找不到 wl_seat"))?
        .clone();
    let im_manager = state
        .im_manager
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("找不到 zwp_input_method_manager_v2"))?
        .clone();

    let im = im_manager.get_input_method(&seat, &qh, ());
    state.im = Some(im);

    if let Some(vk_manager) = &state.vk_manager {
        let vk = vk_manager.create_virtual_keyboard(&seat, &qh, ());
        state.vk = Some(vk);
    } else {
        eprintln!("警告：找不到 zwp_virtual_keyboard_manager_v1，未映射按鍵將被吞掉");
    }

    event_queue.roundtrip(&mut state)?;

    eprintln!("hukiime wayland 啟動，等待輸入...");
    // Clear any stale state from previous instance
    state.pending.clear();
    state.pending_forward.clear();
    state.forwarded_keys.clear();
    state.keys_down.clear();
    loop {
        event_queue.blocking_dispatch(&mut state)?;
        event_queue.flush()?;

        let pending: Vec<(u32, ClientMessage)> = state.pending.drain(..).collect();
        // 先把需要的 reference 拷貝出來，避免後面借用衝突
        let compositor_clone = state.compositor.clone();
        let shm_clone = state.shm.clone();
        let im_clone = state.im.clone();
        let qh = event_queue.handle();
        for (serial, msg) in pending {
            let responses = if let Some(socket) = &mut state.socket {
                socket.send(msg)
            } else {
                vec![]
            };
            if let Some(im) = &state.im {
                for response in responses {
                    match response {
                        ServerMessage::Commit { text } => {
                            im.commit_string(text);
                            im.commit(state.serial);
                            state.candidate_window.hide();
                            state.composing = false;
                        }
                        ServerMessage::Preedit { text } => {
                            state.composing = !text.is_empty();
                            let len = text.len() as i32;
                            im.set_preedit_string(text, len, len);
                            im.commit(state.serial);
                            // 修正 3：回到 preedit 狀態時隱藏候選視窗。
                            // 原本只有 Reset 才藏，BS 後 daemon 回 UpdatePreedit 時視窗會殘留。
                            state.candidate_window.hide();
                        }
                        ServerMessage::Reset => {
                            im.set_preedit_string(String::new(), 0, 0);
                            im.commit(state.serial);
                            state.candidate_window.hide();
                            state.composing = false;
                        }
                        ServerMessage::DeleteSurrounding { offset, nchars } => {
                            // 用 virtual keyboard 送真正的按鍵，比 delete_surrounding_text 更通用
                            let keycode = if offset < 0 { 14u32 } else { 111u32 }; // Backspace=14, Delete=111
                            if let Some(vk) = &state.vk {
                                use std::time::{SystemTime, UNIX_EPOCH};
                                let t = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u32;
                                for _ in 0..nchars {
                                    vk.key(t, keycode, 1); // pressed
                                    vk.key(t + 1, keycode, 0); // released
                                }
                            }
                        }
                        ServerMessage::ModeChanged { chinese } => {
                            state.chinese_mode = chinese;
                        }
                        ServerMessage::ShowCandidates { candidates } => {
                            if !candidates.is_empty() {
                                state.candidate_window.show(candidates, compositor_clone.as_ref(), shm_clone.as_ref(), im_clone.as_ref(), &qh);
                            } else {
                                state.candidate_window.hide();
                            }
                        }
                        ServerMessage::None => {}
                        ServerMessage::Config { selkeys, space_is_index0 } => {
                            state.candidate_window.update_selkeys(selkeys, space_is_index0);
                        }
                    }
                }
            }
        }

        // 轉發按鍵，並在每個按鍵前先設定當時捕捉到的 modifier 狀態，
        // 避免批次處理延遲導致 Ctrl 已放開但 key 還沒送出。
        let pending_forward: Vec<(u32, u32, u32, u32)> = state.pending_forward.drain(..).collect();
        for (time, key, key_state, mods) in &pending_forward {
            if let Some(vk) = &state.vk {
                vk.modifiers(*mods, 0, 0, 0);
                vk.key(*time, *key, *key_state);
            }
        }
        // 批次結束後還原目前實際的 modifier 狀態
        if !pending_forward.is_empty() {
            if let Some(vk) = &state.vk {
                let cur_mods = (if state.ctrl_pressed { 0x4u32 } else { 0 })
                    | (if state.alt_pressed  { 0x8u32 } else { 0 })
                    | (if state.shift_pressed { 0x1u32 } else { 0 });
                vk.modifiers(cur_mods, state.mods_latched, state.mods_locked, state.mods_group);
            }
        }

        event_queue.flush()?;
    }
}
