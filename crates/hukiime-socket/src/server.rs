use crate::switching::{SwitchResult, SwitchingManager};
use crate::{ClientMessage, ServerMessage};
use ime_core::{ImeEngine, ImeOutput};
use sidecar::{CandidateLayout, SwitchingConfig, UiConfig};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

pub struct ServerState {
    pub engine: Box<dyn ImeEngine + Send>,
    pub switching: SwitchingManager,
    pub candidate_page: usize,
    pub all_candidates: Vec<String>,
    pub ui: UiConfig,
    pub ime_name: String,
}

impl ServerState {
    pub fn new(engine: Box<dyn ImeEngine + Send>, switching_config: SwitchingConfig, ui: UiConfig, ime_name: String) -> Self {
        Self {
            engine,
            switching: SwitchingManager::new(switching_config),
            candidate_page: 0,
            all_candidates: Vec::new(),
            ui,
            ime_name,
        }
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
                continue; // None is the sentinel; skip intermediate Nones
            }
            let json = serde_json::to_string(&response)?;
            writer.write_all(json.as_bytes()).await?;
            writer.write_all(b"\n").await?;
        }
        // Sentinel: always end each request's response sequence with None so clients
        // can break immediately instead of waiting for a read timeout.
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
    if msg == ClientMessage::GetStatus {
        let state = state.lock().unwrap();
        return vec![ServerMessage::Status { chinese: state.switching.chinese_mode }];
    }

    let mut state = state.lock().unwrap();

    let switch_result = state.switching.handle(&msg);
    if switch_result == SwitchResult::Switched {
        let raw_buffer: String = state.engine.buffer().iter().collect();
        state.engine.reset();
        let mode_changed = ServerMessage::ModeChanged { chinese: state.switching.chinese_mode };
        if !raw_buffer.is_empty() {
            // If there was a buffer, commit the raw key sequence first, then send the mode change
            // (matches fcitx5 behavior)
            return vec![ServerMessage::Commit { text: raw_buffer }, mode_changed];
        }
        return vec![mode_changed];
    }

    // Activate/Deactivate are handled regardless of zh/en mode
    match &msg {
        ClientMessage::Activate => {
            state.engine.reset();
            state.switching.chinese_mode = state.switching.default_chinese_mode();
            return vec![
                ServerMessage::Reset,
                ServerMessage::ModeChanged { chinese: state.switching.chinese_mode },
                ServerMessage::Config {
                    selkeys: state.engine.selkeys().to_vec(),
                    space_is_index0: state.engine.space_is_index0(),
                    candidate_layout_vertical: state.ui.candidate_layout == CandidateLayout::Vertical,
                    ime_name: state.ime_name.clone(),
                },
            ];
        }
        ClientMessage::Deactivate => {
            state.engine.reset();
            return vec![ServerMessage::Reset];
        }
        _ => {}
    }

    // English mode
    if !state.switching.chinese_mode {
        if let ClientMessage::KeyEvent { key, modifiers } = msg {
            return match key {
                '\x00' => vec![ServerMessage::None], // lone Shift tap, already handled as toggle
                '\x08' => vec![ServerMessage::DeleteSurrounding {
                    offset: -1,
                    nchars: 1,
                }],
                '\x1b' => vec![ServerMessage::None], // ESC passthrough
                '\x7f' => vec![ServerMessage::DeleteSurrounding {
                    offset: 0,
                    nchars: 1,
                }],
                '\n' => vec![ServerMessage::Commit {
                    text: "\n".to_string(),
                }],
                _ => {
                    // Shift+letter → uppercase; Shift+symbol → corresponding symbol
                    let text = if modifiers.shift && key.is_ascii_lowercase() {
                        key.to_ascii_uppercase().to_string()
                    } else {
                        key.to_string()
                    };
                    vec![ServerMessage::Commit { text }]
                }
            };
        }
        return vec![ServerMessage::None];
    }

    // Chinese mode
    match msg {
        ClientMessage::Activate => {
            state.engine.reset();
            state.switching.chinese_mode = state.switching.default_chinese_mode();
            vec![
                ServerMessage::Reset,
                ServerMessage::ModeChanged { chinese: state.switching.chinese_mode },
                ServerMessage::Config {
                    selkeys: state.engine.selkeys().to_vec(),
                    space_is_index0: state.engine.space_is_index0(),
                    candidate_layout_vertical: state.ui.candidate_layout == CandidateLayout::Vertical,
                    ime_name: state.ime_name.clone(),
                },
            ]
        }
        ClientMessage::Deactivate => {
            state.engine.reset();
            vec![ServerMessage::Reset]
        }
        ClientMessage::KeyEvent { key, .. } => {
            // PgUp / PgDn → page through candidates
            // If on page > 0, intercept selkey/space and apply page offset
            if state.candidate_page > 0 && !state.all_candidates.is_empty() {
                let selkeys = state.engine.selkeys().to_vec();
                let space_is_index0 = state.engine.space_is_index0();
                let maybe_idx = if key == ' ' && space_is_index0 {
                    Some(0usize)
                } else if let Some(i) = selkeys.iter().position(|&k| k == key) {
                    Some(if space_is_index0 { i + 1 } else { i })
                } else {
                    None
                };
                if let Some(rel_idx) = maybe_idx {
                    let abs_idx = state.candidate_page * PAGE_SIZE + rel_idx;
                    if abs_idx < state.all_candidates.len() {
                        let text = state.all_candidates[abs_idx].clone();
                        state.engine.reset();
                        state.all_candidates.clear();
                        state.candidate_page = 0;
                        return vec![ServerMessage::Commit { text }];
                    }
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
            // ESC: always clear the buffer
            if key == '\x1b' {
                state.engine.reset();
                return vec![ServerMessage::Reset];
            }

            let has_buffer = !state.engine.buffer().is_empty();
            let output = state.engine.process_key(key);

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
                        candidates
                            .iter()
                            .enumerate()
                            .map(|(i, c)| format!("{}:{}", i, c))
                            .collect::<Vec<_>>()
                            .join("  ")
                    );
                    let preedit_text = state.engine.preedit();
                    state.all_candidates = candidates;
                    state.candidate_page = 0;
                    let page = page_candidates(&state.all_candidates, state.candidate_page);
                    let mut msgs = Vec::new();
                    if !preedit_text.is_empty() {
                        msgs.push(ServerMessage::Preedit { text: preedit_text });
                    }
                    msgs.push(ServerMessage::ShowCandidates { candidates: page });
                    msgs
                }
                ImeOutput::CommitAndCompose(text, next) => {
                    // Commit first character, then send the state for the next composition
                    let next_msg = match *next {
                        ImeOutput::UpdatePreedit(t) => ServerMessage::Preedit { text: t },
                        ImeOutput::ShowCandidates(c) => {
                            eprintln!(
                                "candidates: {}",
                                c.iter()
                                    .enumerate()
                                    .map(|(i, s)| format!("{}:{}", i, s))
                                    .collect::<Vec<_>>()
                                    .join("  ")
                            );
                            state.all_candidates = c;
                            state.candidate_page = 0;
                            let page = page_candidates(&state.all_candidates, 0);
                            ServerMessage::ShowCandidates { candidates: page }
                        }
                        ImeOutput::Commit(t) => ServerMessage::Commit { text: t },
                        ImeOutput::Reset => ServerMessage::Reset,
                        _ => ServerMessage::None,
                    };
                    return vec![ServerMessage::Commit { text }, next_msg];
                }
                ImeOutput::Reset => {
                    state.all_candidates.clear();
                    state.candidate_page = 0;
                    if key == '\x08' && !has_buffer {
                        // Buffer was already empty: Backspace should delete the preceding committed character
                        vec![ServerMessage::DeleteSurrounding {
                            offset: -1,
                            nchars: 1,
                        }]
                    } else if !has_buffer && !matches!(key, '\x08' | '\n' | '\x1b' | '\x7f' | ' ' | '\x00') {
                        // Non-root key pressed with empty buffer in Chinese mode → commit as-is
                        vec![ServerMessage::Commit { text: key.to_string() }]
                    } else {
                        vec![ServerMessage::Reset]
                    }
                }
                ImeOutput::None => {
                    // Non-root, non-selkey key with empty buffer → commit as-is
                    if !has_buffer && !matches!(key, '\x08' | '\n' | '\x1b' | '\x7f' | ' ' | '\x00') {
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
        ClientMessage::SetChineseMode(_) => vec![ServerMessage::None],
        ClientMessage::GetStatus => vec![ServerMessage::None], // handled above, unreachable
    }
}
