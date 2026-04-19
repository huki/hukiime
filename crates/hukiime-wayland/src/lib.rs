pub mod text_input_v3 {
    use wayland_backend;
    use wayland_client;
    use wayland_client::protocol::*;
    pub mod __interfaces {
        use wayland_backend;
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!(
            "protocols/text-input-unstable-v3.xml"
        );
    }
    use self::__interfaces::*;
    wayland_scanner::generate_client_code!(
        "protocols/text-input-unstable-v3.xml"
    );
}

pub mod input_method_v2 {
    #![allow(dead_code, non_camel_case_types, unused_unsafe, unused_variables)]
    #![allow(non_upper_case_globals, non_snake_case, unused_imports)]
    #![allow(missing_docs, clippy::all)]

    use wayland_client;
    use wayland_client::protocol::*;
    use super::text_input_v3;

    pub mod __interfaces {
        use wayland_backend;
        use wayland_client::protocol::__interfaces::*;
        use super::super::text_input_v3::__interfaces::*;
        wayland_scanner::generate_interfaces!(
            "protocols/input-method-unstable-v2.xml"
        );
    }
    use self::__interfaces::*;
    use super::text_input_v3::zwp_text_input_v3;

    wayland_scanner::generate_client_code!(
        "protocols/input-method-unstable-v2.xml"
    );
}

use hukiime_socket::{ClientMessage, Modifiers, ServerMessage, socket_path};
use input_method_v2::{
    zwp_input_method_keyboard_grab_v2, zwp_input_method_manager_v2, zwp_input_method_v2,
};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use wayland_client::{
    delegate_noop,
    protocol::{wl_keyboard, wl_registry, wl_seat},
    Connection, Dispatch, QueueHandle,
};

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
        Ok(Self { writer: stream, reader })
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
                    if trimmed.is_empty() { continue; }
                    if let Ok(resp) = serde_json::from_str::<ServerMessage>(trimmed) {
                        responses.push(resp);
                    }
                }
            }
        }
        responses
    }
}

pub struct ImeState {
    pub socket: Option<SocketClient>,
    pub im_manager: Option<zwp_input_method_manager_v2::ZwpInputMethodManagerV2>,
    pub im: Option<zwp_input_method_v2::ZwpInputMethodV2>,
    pub seat: Option<wl_seat::WlSeat>,
    pub active: bool,
    pub serial: u32,
    pub ctrl_pressed: bool,
    pub shift_pressed: bool,   // ← 加這行
    pub grab: Option<zwp_input_method_keyboard_grab_v2::ZwpInputMethodKeyboardGrabV2>,
    pub pending: Vec<(u32, ClientMessage)>, // (serial, message)
}

impl ImeState {
    pub fn new() -> Self {
        Self {
            socket: SocketClient::connect().ok(),
            im_manager: None,
            im: None,
            seat: None,
            active: false,
            serial: 0,
            ctrl_pressed: false,
            shift_pressed: false,
            grab: None,
            pending: Vec::new(),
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
        if let wl_registry::Event::Global { name, interface, version } = event {
            match interface.as_str() {
                "wl_seat" => {
                    let seat = registry.bind::<wl_seat::WlSeat, _, _>(
                        name, version.min(7), qh, ()
                    );
                    state.seat = Some(seat);
                }
                "zwp_input_method_manager_v2" => {
                    let mgr = registry
                        .bind::<zwp_input_method_manager_v2::ZwpInputMethodManagerV2, _, _>(
                            name, 1, qh, ()
                        );
                    state.im_manager = Some(mgr);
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
                state.pending.push((0, ClientMessage::Activate));
            }
            zwp_input_method_v2::Event::Deactivate => {
                eprintln!("=== Deactivate ===");
                state.active = false;
                state.pending.push((state.serial, ClientMessage::Deactivate));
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
            zwp_input_method_keyboard_grab_v2::Event::Modifiers {
                mods_depressed, ..
            } => {
                state.ctrl_pressed = (mods_depressed & 0x4) != 0;
                state.shift_pressed = (mods_depressed & 0x1) != 0;

            }
            zwp_input_method_keyboard_grab_v2::Event::Key {
                key,
                state: key_state,
                serial,
                ..
            } => {
                use wayland_client::WEnum;
                if key_state != WEnum::Value(wl_keyboard::KeyState::Pressed) {
                    return;
                }
                if !state.active {
                    return;
                }
                let is_shift_key = key == 42 || key == 54;
                let Some(ch) = linux_keycode_to_char(key) else {
                    return;
                };
                let modifiers = Modifiers {
                    ctrl: state.ctrl_pressed,
                    shift: is_shift_key || state.shift_pressed,
                    alt: false,
                };
                state.pending.push((serial, ClientMessage::KeyEvent { key: ch, modifiers }));
            }
            _ => {}
        }
    }
}

delegate_noop!(ImeState: ignore wl_seat::WlSeat);
delegate_noop!(ImeState: ignore zwp_input_method_manager_v2::ZwpInputMethodManagerV2);

fn linux_keycode_to_char(keycode: u32) -> Option<char> {
    eprintln!("raw keycode={} evdev={}", keycode, keycode.wrapping_sub(8));
    let ch = match keycode {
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
        57 => ' ',
        14 => '\x08',
        1  => '\x1b',
        42 | 54 => '\x00',
        _ => return None,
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

    let seat = state.seat.as_ref()
        .ok_or_else(|| anyhow::anyhow!("找不到 wl_seat"))?
        .clone();
    let im_manager = state.im_manager.as_ref()
        .ok_or_else(|| anyhow::anyhow!("找不到 zwp_input_method_manager_v2"))?
        .clone();

    let im = im_manager.get_input_method(&seat, &qh, ());
    state.im = Some(im);

    event_queue.roundtrip(&mut state)?;

    eprintln!("hukiime wayland 啟動，等待輸入...");

    loop {
        event_queue.blocking_dispatch(&mut state)?;
        event_queue.flush()?;

        let pending: Vec<(u32, ClientMessage)> = state.pending.drain(..).collect();
        if !pending.is_empty() { eprintln!("處理 {} 個 pending", pending.len()); }
        for (serial, msg) in pending {
            let responses = if let Some(socket) = &mut state.socket {
                socket.send(msg)
            } else {
                vec![]
            };
            eprintln!("responses: {:?}", responses);
            if let Some(im) = &state.im {
                for response in responses {
                    match response {
                        ServerMessage::Commit { text } => {
                            im.commit_string(text);
                            im.commit(state.serial);
                        }
                        ServerMessage::Preedit { text } => {
                            let len = text.len() as i32;
                            im.set_preedit_string(text, len, len);
                            im.commit(state.serial);
                        }
                        ServerMessage::Reset => {
                            im.set_preedit_string(String::new(), 0, 0);
                            im.commit(state.serial);
                        }
                        ServerMessage::DeleteSurrounding { .. } => {
                            im.delete_surrounding_text(1, 0);
                            im.commit(state.serial);
                        }
                        ServerMessage::ModeChanged { .. } => {}
                        ServerMessage::ShowCandidates { .. } => {}
                        ServerMessage::None => {}
                    }
                }
            }
        }
        event_queue.flush()?;
    }
}
