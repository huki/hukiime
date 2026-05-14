pub mod server;
pub mod switching;

#[cfg(unix)]
use libc;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    KeyEvent { key: char, modifiers: Modifiers },
    Activate,
    Deactivate,
    SetChineseMode(bool),
    PageUp,
    PageDown,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    Commit { text: String },
    Preedit { text: String },
    ShowCandidates { candidates: Vec<String> },
    ModeChanged { chinese: bool },
    DeleteSurrounding { offset: i32, nchars: i32 },
    Reset,
    None,
    Config {
    selkeys: Vec<char>,
    space_is_index0: bool,
},
}

#[derive(Debug, Serialize, Deserialize, Default)]
pub struct Modifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

/// TCP port used on Windows (daemon listens on 127.0.0.1:PORT).
pub const PORT: u16 = 51423;

/// Returns the Unix socket path (Unix only).
#[cfg(unix)]
pub fn socket_path() -> std::path::PathBuf {
    let uid = unsafe { libc::getuid() };
    std::path::PathBuf::from(format!("/run/user/{}/hukiime.sock", uid))
}
