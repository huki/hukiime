use crate::switching::{SwitchResult, SwitchingManager};
use crate::{socket_path, ClientMessage, ServerMessage};
use ime_core::{ImeEngine, ImeOutput};
use sidecar::SwitchingConfig;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

pub struct ServerState {
    pub engine: Box<dyn ImeEngine + Send>,
    pub switching: SwitchingManager,
}

impl ServerState {
    pub fn new(engine: Box<dyn ImeEngine + Send>, switching_config: SwitchingConfig) -> Self {
        Self {
            engine,
            switching: SwitchingManager::new(switching_config),
        }
    }
}

pub async fn run_server(state: Arc<Mutex<ServerState>>) -> anyhow::Result<()> {
    let path = socket_path();
    if path.exists() {
        std::fs::remove_file(&path)?;
    }
    let listener = UnixListener::bind(&path)?;
    eprintln!("hukiime socket 監聽：{}", path.display());
    loop {
        let (stream, _) = listener.accept().await?;
        let state = Arc::clone(&state);
        tokio::spawn(async move {
            if let Err(e) = handle_client(stream, state).await {
                eprintln!("client 連線錯誤：{e}");
            }
        });
    }
}

async fn handle_client(stream: UnixStream, state: Arc<Mutex<ServerState>>) -> anyhow::Result<()> {
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    eprintln!("新的 client 連線");
    while let Some(line) = lines.next_line().await? {
        let msg: ClientMessage = match serde_json::from_str(&line) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("解析訊息失敗：{e}：{line}");
                continue;
            }
        };
        let responses = process_message(msg, &state);
        for response in responses {
            let json = serde_json::to_string(&response)?;
            writer.write_all(json.as_bytes()).await?;
            writer.write_all(b"\n").await?;
        }
    }
    eprintln!("client 斷線");
    Ok(())
}

fn process_message(msg: ClientMessage, state: &Arc<Mutex<ServerState>>) -> Vec<ServerMessage> {
    let mut state = state.lock().unwrap();

    let switch_result = state.switching.handle(&msg);
    if switch_result == SwitchResult::Switched {
        let raw_buffer: String = state.engine.buffer().iter().collect();
        state.engine.reset();
        let mode_changed = ServerMessage::ModeChanged { chinese: state.switching.chinese_mode };
        if !raw_buffer.is_empty() {
            // 有 buffer 時：先把字根 ASCII 送出，再切模式（同 fcitx5 行為）
            return vec![ServerMessage::Commit { text: raw_buffer }, mode_changed];
        }
        return vec![mode_changed];
    }

    // Activate/Deactivate 不管中英文模式都要處理
    match &msg {
        ClientMessage::Activate => {
            state.engine.reset();
            state.switching.chinese_mode = state.switching.default_chinese_mode();
            return vec![
                ServerMessage::Reset,
                ServerMessage::ModeChanged { chinese: state.switching.chinese_mode },
            ];
        }
        ClientMessage::Deactivate => {
            state.engine.reset();
            return vec![ServerMessage::Reset];
        }
        _ => {}
    }

    // 英文模式
    if !state.switching.chinese_mode {
        if let ClientMessage::KeyEvent { key, modifiers } = msg {
            return match key {
                '\x00' => vec![ServerMessage::None], // Shift 單獨按，已處理切換
                '\x08' => vec![ServerMessage::DeleteSurrounding {
                    offset: -1,
                    nchars: 1,
                }],
                '\x1b' => vec![ServerMessage::None], // ESC 穿透
                '\x7f' => vec![ServerMessage::DeleteSurrounding {
                    offset: 0,
                    nchars: 1,
                }],
                '\n' => vec![ServerMessage::Commit {
                    text: "\n".to_string(),
                }],
                _ => {
                    // Shift+字母 → 大寫，Shift+符號 → 對應符號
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

    // 中文模式
    match msg {
        ClientMessage::Activate => {
            state.engine.reset();
            // 每次 activate 恢復預設中英文模式
            state.switching.chinese_mode = state.switching.default_chinese_mode();
            vec![ServerMessage::Reset]
        }
        ClientMessage::Deactivate => {
            state.engine.reset();
            vec![ServerMessage::Reset]
        }
        ClientMessage::KeyEvent { key, .. } => {
            // ESC：不管三七二十一，清空 buffer
            if key == '\x1b' {
                state.engine.reset();
                return vec![ServerMessage::Reset];
            }

            let has_buffer = !state.engine.buffer().is_empty();
            let output = state.engine.process_key(key);

            match output {
                ImeOutput::Commit(text) => vec![ServerMessage::Commit { text }],
                ImeOutput::UpdatePreedit(text) => vec![ServerMessage::Preedit { text }],
                ImeOutput::ShowCandidates(candidates) => {
                    eprintln!(
                        "候選字：{}",
                        candidates
                            .iter()
                            .enumerate()
                            .map(|(i, c)| format!("{}:{}", i, c))
                            .collect::<Vec<_>>()
                            .join("  ")
                    );
                    if candidates.len() == 1 {
                        // 唯一候選直接送出，並重置引擎狀態
                        state.engine.reset();
                        vec![ServerMessage::Commit {
                            text: candidates[0].clone(),
                        }]
                    } else {
                        vec![ServerMessage::ShowCandidates { candidates }]
                    }
                }
                ImeOutput::CommitAndCompose(text, next) => {
                    // 先送出第一個字，再送出新組字的狀態
                    let next_msg = match *next {
                        ImeOutput::UpdatePreedit(t) => ServerMessage::Preedit { text: t },
                        ImeOutput::ShowCandidates(c) => {
                            eprintln!(
                                "候選字：{}",
                                c.iter()
                                    .enumerate()
                                    .map(|(i, s)| format!("{}:{}", i, s))
                                    .collect::<Vec<_>>()
                                    .join("  ")
                            );
                            if c.len() == 1 {
                                ServerMessage::Commit { text: c[0].clone() }
                            } else {
                                ServerMessage::ShowCandidates { candidates: c }
                            }
                        }
                        ImeOutput::Commit(t) => ServerMessage::Commit { text: t },
                        ImeOutput::Reset => ServerMessage::Reset,
                        _ => ServerMessage::None,
                    };
                    return vec![ServerMessage::Commit { text }, next_msg];
                }
                ImeOutput::Reset => {
                    // buffer 被清空
                    if key == '\x08' && !has_buffer {
                        // buffer 本來就空，backspace 應該刪前一個已送出的字
                        vec![ServerMessage::DeleteSurrounding {
                            offset: -1,
                            nchars: 1,
                        }]
                    } else {
                        vec![ServerMessage::Reset]
                    }
                }
                ImeOutput::None => vec![ServerMessage::None],
            }
        }
        ClientMessage::SetChineseMode(_) => vec![ServerMessage::None],
    }
}
