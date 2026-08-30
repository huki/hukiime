use crate::switching::{SwitchResult, SwitchingManager};
use crate::{ClientMessage, EngineInfo, ServerMessage};
use ime_core::{ImeEngine, ImeOutput};
use sidecar::{abs_index, CandidateLayout, SwitchingConfig, UiConfig};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

pub struct EngineSlot {
    pub engine: Box<dyn ImeEngine + Send>,
    pub switching: SwitchingManager,
    pub ui: UiConfig,
    pub ime_name: String,
    pub icon: Option<String>,
}

impl EngineSlot {
    pub fn new(
        engine: Box<dyn ImeEngine + Send>,
        switching_config: SwitchingConfig,
        ui: UiConfig,
        ime_name: String,
        icon: Option<String>,
    ) -> Self {
        Self { engine, switching: SwitchingManager::new(switching_config), ui, ime_name, icon }
    }
}

pub struct ServerState {
    pub slots: Vec<EngineSlot>,
    pub current: usize,
    pub candidate_page: usize,
    pub all_candidates: Vec<String>,
}

impl ServerState {
    pub fn new_multi(slots: Vec<EngineSlot>) -> Self {
        Self { slots, current: 0, candidate_page: 0, all_candidates: Vec::new() }
    }

    /// Clear the engine buffer and all pagination state.
    pub fn reset_composition(&mut self) {
        self.slots[self.current].engine.reset();
        self.all_candidates.clear();
        self.candidate_page = 0;
    }

    /// Convenience constructor for a single-engine setup.
    pub fn new(
        engine: Box<dyn ImeEngine + Send>,
        switching_config: SwitchingConfig,
        ui: UiConfig,
        ime_name: String,
    ) -> Self {
        Self::new_multi(vec![EngineSlot::new(engine, switching_config, ui, ime_name, None)])
    }
}

#[cfg(unix)]
pub async fn run_server(state: Arc<Mutex<ServerState>>) -> anyhow::Result<()> {
    use crate::socket_path;
    use tokio::net::UnixListener;
    let path = socket_path();
    if path.exists() {
        std::fs::remove_file(&path)?;
    }
    let listener = UnixListener::bind(&path)?;
    eprintln!("hukiime listening on: {}", path.display());
    loop {
        let (stream, _) = listener.accept().await?;
        let state = Arc::clone(&state);
        tokio::spawn(async move {
            if let Err(e) = handle_client(stream, state).await {
                eprintln!("client connection error: {e}");
            }
        });
    }
}

#[cfg(windows)]
pub async fn run_server(state: Arc<Mutex<ServerState>>) -> anyhow::Result<()> {
    use tokio::net::TcpListener;
    let addr = format!("127.0.0.1:{}", crate::PORT);
    let listener = TcpListener::bind(&addr).await?;
    eprintln!("hukiime listening on tcp: {}", addr);
    loop {
        let (stream, _) = listener.accept().await?;
        let state = Arc::clone(&state);
        tokio::spawn(async move {
            if let Err(e) = handle_client(stream, state).await {
                eprintln!("client connection error: {e}");
            }
        });
    }
}

async fn handle_client<S>(stream: S, state: Arc<Mutex<ServerState>>) -> anyhow::Result<()>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send,
{
    let (reader, mut writer) = tokio::io::split(stream);
    let mut lines = BufReader::new(reader).lines();
    eprintln!("client connected");
    while let Some(line) = lines.next_line().await? {
        let msg: ClientMessage = match serde_json::from_str(&line) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("failed to parse message: {e}: {line}");
                writer.write_all(b"{\"type\":\"none\"}\n").await?;
                continue;
            }
        };
        let responses = process_message(msg, &state);
        for response in responses {
            if matches!(response, ServerMessage::None) {
                continue;
            }
            let json = serde_json::to_string(&response)?;
            writer.write_all(json.as_bytes()).await?;
            writer.write_all(b"\n").await?;
        }
        writer.write_all(b"{\"type\":\"none\"}\n").await?;
    }
    eprintln!("client disconnected");
    Ok(())
}

const PAGE_SIZE: usize = 10;

fn page_candidates(all: &[String], page: usize) -> Vec<String> {
    let start = page * PAGE_SIZE;
    all.iter().skip(start).take(PAGE_SIZE).cloned().collect()
}

fn process_message(msg: ClientMessage, state: &Arc<Mutex<ServerState>>) -> Vec<ServerMessage> {
    // GetStatus: lock briefly, no mode change
    if msg == ClientMessage::GetStatus {
        let state = state.lock().unwrap();
        let cur = state.current;
        return vec![ServerMessage::Status {
            chinese: state.slots[cur].switching.chinese_mode,
            engine_index: cur,
            ime_name: state.slots[cur].ime_name.clone(),
            icon: state.slots[cur].icon.clone(),
        }];
    }

    // GetEngines: return list of all loaded engines
    if msg == ClientMessage::GetEngines {
        let state = state.lock().unwrap();
        let engines = state.slots.iter().enumerate().map(|(i, s)| EngineInfo {
            index: i,
            ime_name: s.ime_name.clone(),
            icon: s.icon.clone(),
            active: i == state.current,
        }).collect();
        return vec![ServerMessage::EngineList { engines }];
    }

    // NextEngine: cycle EN → Engine[0] ZH → Engine[1] ZH → … → EN
    if msg == ClientMessage::NextEngine {
        let mut state = state.lock().unwrap();
        let cur = state.current;
        let chinese = state.slots[cur].switching.chinese_mode;

        // Commit any in-progress buffer before switching
        let raw_buffer: String = state.slots[cur].engine.buffer().iter().collect();
        state.reset_composition();

        let (next_idx, next_chinese) = if !chinese {
            // EN → Engine[0] in Chinese mode
            (0, true)
        } else if cur + 1 < state.slots.len() {
            // ZH Engine[n] → ZH Engine[n+1]
            (cur + 1, true)
        } else {
            // ZH last engine → EN, reset to Engine[0]
            (0, false)
        };

        state.current = next_idx;
        state.slots[next_idx].switching.chinese_mode = next_chinese;
        state.slots[next_idx].engine.reset();

        let config_msg = ServerMessage::Config {
            selkeys: state.slots[next_idx].engine.selkeys().to_vec(),
            space_is_index0: state.slots[next_idx].engine.space_is_index0(),
            candidate_layout_vertical: state.slots[next_idx].ui.candidate_layout == CandidateLayout::Vertical,
            ime_name: state.slots[next_idx].ime_name.clone(),
        };
        let engine_changed = ServerMessage::EngineChanged {
            index: next_idx,
            ime_name: state.slots[next_idx].ime_name.clone(),
            chinese: next_chinese,
            icon: state.slots[next_idx].icon.clone(),
        };
        let mut msgs = Vec::new();
        if !raw_buffer.is_empty() {
            msgs.push(ServerMessage::Commit { text: raw_buffer });
        }
        msgs.push(config_msg);
        msgs.push(engine_changed);
        return msgs;
    }

    let mut state = state.lock().unwrap();
    let cur = state.current;

    let switch_result = state.slots[cur].switching.handle(&msg);
    if switch_result == SwitchResult::Switched {
        let raw_buffer: String = state.slots[cur].engine.buffer().iter().collect();
        state.reset_composition();
        let mode_changed = ServerMessage::ModeChanged { chinese: state.slots[cur].switching.chinese_mode };
        if !raw_buffer.is_empty() {
            return vec![ServerMessage::Commit { text: raw_buffer }, mode_changed];
        }
        return vec![mode_changed];
    }

    // Activate/Deactivate handled regardless of zh/en mode
    match &msg {
        ClientMessage::Activate => {
            state.reset_composition();
            return vec![
                ServerMessage::Reset,
                ServerMessage::ModeChanged { chinese: state.slots[cur].switching.chinese_mode },
                ServerMessage::Config {
                    selkeys: state.slots[cur].engine.selkeys().to_vec(),
                    space_is_index0: state.slots[cur].engine.space_is_index0(),
                    candidate_layout_vertical: state.slots[cur].ui.candidate_layout == CandidateLayout::Vertical,
                    ime_name: state.slots[cur].ime_name.clone(),
                },
            ];
        }
        ClientMessage::Deactivate => {
            state.slots[cur].engine.reset();
            return vec![ServerMessage::Reset];
        }
        _ => {}
    }

    // English mode
    if !state.slots[cur].switching.chinese_mode {
        if let ClientMessage::KeyEvent { key, modifiers } = msg {
            return match key {
                '\x00' => vec![ServerMessage::None],
                '\x08' => vec![ServerMessage::DeleteSurrounding { offset: -1, nchars: 1 }],
                '\x1b' => vec![ServerMessage::None],
                '\x7f' => vec![ServerMessage::DeleteSurrounding { offset: 0, nchars: 1 }],
                '\n' => vec![ServerMessage::Commit { text: "\n".to_string() }],
                _ => {
                    // Control chars (not already handled above, e.g. vertical tab \x0b,
                    // form feed, \r) must not be committed as literal text (B9).
                    if key.is_ascii_control() {
                        vec![ServerMessage::None]
                    } else {
                        let text = if modifiers.shift && key.is_ascii_lowercase() {
                            key.to_ascii_uppercase().to_string()
                        } else {
                            key.to_string()
                        };
                        vec![ServerMessage::Commit { text }]
                    }
                }
            };
        }
        return vec![ServerMessage::None];
    }

    // Chinese mode
    match msg {
        ClientMessage::KeyEvent { key, modifiers } => {
            // Shift + candidate key: select the candidate only when the selkey
            // is actually in play (candidate window open and the key's slot is
            // within range, page offset included). Otherwise Shift+printable
            // commits the shifted literal and clears the in-progress buffer
            // (Shift+[ → "{", Shift+A → "A") — standard gcin/xcin/PIME
            // convention. (Shift+whitespace is NOT handled here: it stays on
            // the control-key path below.) Unified 4-端 rule: adapters route
            // shifted keys to the daemon instead of bypassing it via a
            // virtual keyboard — see AGENTS.md「Key routing rules」.
            if modifiers.shift && !key.is_ascii_control() && !key.is_whitespace() {
                let selkeys = state.slots[cur].engine.selkeys().to_vec();
                let space_is_index0 = state.slots[cur].engine.space_is_index0();
                let selkey_active = selkeys.iter().position(|&k| k == key)
                    .map(|i| state.candidate_page * PAGE_SIZE + abs_index(space_is_index0, i))
                    .map_or(false, |abs_idx| abs_idx < state.all_candidates.len());
                if !selkey_active {
                    state.reset_composition();
                    return vec![ServerMessage::Commit { text: key.to_string() }];
                }
                // Active selkey with candidates open: fall through to the
                // normal selkey selection below.
            }
            if state.candidate_page > 0 && !state.all_candidates.is_empty() {
                let selkeys = state.slots[cur].engine.selkeys().to_vec();
                let space_is_index0 = state.slots[cur].engine.space_is_index0();
                let maybe_idx = if key == ' ' && space_is_index0 {
                    Some(0usize)
                } else if let Some(i) = selkeys.iter().position(|&k| k == key) {
                    Some(abs_index(space_is_index0, i))
                } else {
                    None
                };
                if let Some(rel_idx) = maybe_idx {
                    let abs_idx = state.candidate_page * PAGE_SIZE + rel_idx;
                    if abs_idx < state.all_candidates.len() {
                        let text = state.all_candidates[abs_idx].clone();
                        state.slots[cur].engine.reset();
                        state.all_candidates.clear();
                        state.candidate_page = 0;
                        return vec![ServerMessage::Commit { text }];
                    }
                    // Out-of-range selkey on a later page: swallow it.
                    // Falling through to the engine would commit a page-0
                    // candidate from its stale full list.
                    return vec![ServerMessage::None];
                }
            }
            if key == '\x0b' {
                if !state.all_candidates.is_empty() && state.candidate_page > 0 {
                    state.candidate_page -= 1;
                    let page = page_candidates(&state.all_candidates, state.candidate_page);
                    return vec![ServerMessage::ShowCandidates { candidates: page }];
                }
                return vec![ServerMessage::None];
            }
            if key == '\x0c' {
                if !state.all_candidates.is_empty() {
                    let next = state.candidate_page + 1;
                    if next * PAGE_SIZE < state.all_candidates.len() {
                        state.candidate_page = next;
                        let page = page_candidates(&state.all_candidates, state.candidate_page);
                        return vec![ServerMessage::ShowCandidates { candidates: page }];
                    }
                }
                return vec![ServerMessage::None];
            }
            if key == '\x1b' {
                state.slots[cur].engine.reset();
                return vec![ServerMessage::Reset];
            }

            let has_buffer = !state.slots[cur].engine.buffer().is_empty();
            let output = state.slots[cur].engine.process_key(key);

            match output {
                ImeOutput::Commit(text) => {
                    state.all_candidates.clear();
                    state.candidate_page = 0;
                    vec![ServerMessage::Commit { text }]
                }
                ImeOutput::UpdatePreedit(text) => vec![ServerMessage::Preedit { text }],
                ImeOutput::ShowCandidates(candidates) => {
                    eprintln!(
                        "candidates: {}",
                        candidates.iter().enumerate()
                            .map(|(i, c)| format!("{}:{}", i, c))
                            .collect::<Vec<_>>().join("  ")
                    );
                    let preedit_text = state.slots[cur].engine.preedit();
                    state.all_candidates = candidates;
                    state.candidate_page = 0;
                    let page = page_candidates(&state.all_candidates, 0);
                    let mut msgs = Vec::new();
                    if !preedit_text.is_empty() {
                        msgs.push(ServerMessage::Preedit { text: preedit_text });
                    }
                    msgs.push(ServerMessage::ShowCandidates { candidates: page });
                    msgs
                }
                ImeOutput::CommitAndCompose(text, next) => {
                    state.all_candidates.clear();
                    state.candidate_page = 0;
                    let mut msgs = vec![ServerMessage::Commit { text }];
                    match *next {
                        ImeOutput::UpdatePreedit(t) => {
                            msgs.push(ServerMessage::Preedit { text: t });
                        }
                        ImeOutput::ShowCandidates(c) => {
                            eprintln!(
                                "candidates: {}",
                                c.iter().enumerate()
                                    .map(|(i, s)| format!("{}:{}", i, s))
                                    .collect::<Vec<_>>().join("  ")
                            );
                            let preedit_text = state.slots[cur].engine.preedit();
                            state.all_candidates = c;
                            let page = page_candidates(&state.all_candidates, 0);
                            if !preedit_text.is_empty() {
                                msgs.push(ServerMessage::Preedit { text: preedit_text });
                            }
                            msgs.push(ServerMessage::ShowCandidates { candidates: page });
                        }
                        ImeOutput::Commit(t) => msgs.push(ServerMessage::Commit { text: t }),
                        ImeOutput::Reset => msgs.push(ServerMessage::Reset),
                        _ => {}
                    }
                    return msgs;
                }
                ImeOutput::Reset => {
                    state.all_candidates.clear();
                    state.candidate_page = 0;
                    if key == '\x08' && !has_buffer {
                        vec![ServerMessage::DeleteSurrounding { offset: -1, nchars: 1 }]
                    } else if !has_buffer && !matches!(key, '\x08' | '\n' | '\x1b' | '\x7f' | '\x00') {
                        vec![ServerMessage::Commit { text: key.to_string() }]
                    } else {
                        vec![ServerMessage::Reset]
                    }
                }
                ImeOutput::None => {
                    if !has_buffer && !matches!(key, '\x08' | '\n' | '\x1b' | '\x7f' | '\x00') {
                        vec![ServerMessage::Commit { text: key.to_string() }]
                    } else {
                        vec![ServerMessage::None]
                    }
                }
            }
        }
        ClientMessage::PageUp => {
            if !state.all_candidates.is_empty() && state.candidate_page > 0 {
                state.candidate_page -= 1;
                let page = page_candidates(&state.all_candidates, state.candidate_page);
                vec![ServerMessage::ShowCandidates { candidates: page }]
            } else {
                vec![ServerMessage::None]
            }
        }
        ClientMessage::PageDown => {
            if !state.all_candidates.is_empty() {
                let next_page = state.candidate_page + 1;
                if next_page * PAGE_SIZE < state.all_candidates.len() {
                    state.candidate_page = next_page;
                    let page = page_candidates(&state.all_candidates, state.candidate_page);
                    vec![ServerMessage::ShowCandidates { candidates: page }]
                } else {
                    vec![ServerMessage::None]
                }
            } else {
                vec![ServerMessage::None]
            }
        }
        ClientMessage::SetChineseMode { .. } => vec![ServerMessage::None], // handled above via Switched
        ClientMessage::Activate | ClientMessage::Deactivate => vec![ServerMessage::None], // handled at top
        ClientMessage::GetStatus => vec![ServerMessage::None],         // handled at top
        ClientMessage::NextEngine => vec![ServerMessage::None],        // handled at top
        ClientMessage::GetEngines => vec![ServerMessage::None],        // handled at top
    }
}
