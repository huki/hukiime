pub mod server;
pub mod switching;

use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    KeyEvent { key: char, modifiers: Modifiers },
    Activate,
    Deactivate,
    SetChineseMode(bool),
    PageUp,
    PageDown,
    GetStatus,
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
        candidate_layout_vertical: bool,
        ime_name: String,
    },
    Status { chinese: bool },
}

#[derive(Debug, Serialize, Deserialize, Default, PartialEq)]
pub struct Modifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

pub fn socket_path() -> std::path::PathBuf {
    let uid = unsafe { libc::getuid() };
    std::path::PathBuf::from(format!("/run/user/{}/hukiime.sock", uid))
}
