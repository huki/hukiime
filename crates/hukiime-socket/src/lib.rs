pub mod server;
pub mod switching;

pub const PORT: u16 = 51423;

use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    KeyEvent { key: char, modifiers: Modifiers },
    Activate,
    Deactivate,
    SetChineseMode { chinese: bool },
    PageUp,
    PageDown,
    GetStatus,
    NextEngine,
    GetEngines,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct EngineInfo {
    pub index: usize,
    pub ime_name: String,
    pub icon: Option<String>,
    pub active: bool,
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
    /// Marker line **first** in a batch that is a reply to a client
    /// request — distinct from a push batch (tray mode flip, hot reload),
    /// whose shape is unchanged (`[payload...] → None`). A client reading
    /// its own reply peeks the first line of each batch: if it is
    /// `Reply`, that batch is the reply and the client stops after it;
    /// otherwise it is a push, so the client applies the batch and keeps
    /// reading until it sees a `Reply`-led batch (its own reply) or EOF.
    /// See `send_batch` in `server.rs`.
    Reply,
    Config {
        selkeys: Vec<char>,
        space_is_index0: bool,
        candidate_layout_vertical: bool,
        ime_name: String,
    },
    Status {
        chinese: bool,
        #[serde(default)]
        engine_index: usize,
        #[serde(default)]
        ime_name: String,
        #[serde(default)]
        icon: Option<String>,
    },
    EngineList { engines: Vec<EngineInfo> },
    EngineChanged {
        index: usize,
        ime_name: String,
        chinese: bool,
        icon: Option<String>,
    },
}

#[derive(Debug, Serialize, Deserialize, Default, PartialEq)]
pub struct Modifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

#[cfg(unix)]
pub fn socket_path() -> std::path::PathBuf {
    // Optional override for isolated test/runs (e.g. a second daemon in CI);
    // unset in production, where the per-uid run/user path is used.
    if let Ok(p) = std::env::var("HUKIIME_SOCKET") {
        if !p.is_empty() {
            return std::path::PathBuf::from(p);
        }
    }
    let uid = unsafe { libc::getuid() };
    std::path::PathBuf::from(format!("/run/user/{}/hukiime.sock", uid))
}
