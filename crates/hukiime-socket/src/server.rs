use crate::switching::detect_switch;
use crate::{ClientMessage, EngineInfo, ServerMessage};
use ime_core::{ImeEngine, ImeOutput};
use sidecar::{abs_index, CandidateLayout, SwitchingConfig, SwitchingStyle, UiConfig};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::watch;

/// Read-only engine definition shared by all client connections (B20):
/// one live engine instance per client, cloned from this template.
pub struct EngineSlot {
    pub engine: Box<dyn ImeEngine>,
    pub switching_config: SwitchingConfig,
    pub ui: UiConfig,
    pub ime_name: String,
    pub icon: Option<String>,
}

impl EngineSlot {
    pub fn new(
        engine: Box<dyn ImeEngine>,
        switching_config: SwitchingConfig,
        ui: UiConfig,
        ime_name: String,
        icon: Option<String>,
    ) -> Self {
        Self { engine, switching_config, ui, ime_name, icon }
    }
}

/// Shared across all client connections: the loaded engine definitions.
/// Hot-reloadable: `install()` atomically swaps the bank and bumps `version`;
/// each connection snapshots the bank into its live state and catches up via
/// `ClientState::reload()` (version compare, polled every `RELOAD_POLL`).
pub struct ServerState {
    slots: RwLock<Option<Vec<EngineSlot>>>,
    defaults: RwLock<Vec<bool>>,
    version: AtomicU64,
    /// Shared zh/en mode for every client connection. The mode is a machine
    /// property (like fcitx/ibus single IME state), not per-window state — a
    /// tray poll or a second app must see the same mode the typing user set.
    /// Buffer/candidates/page remain per-client (B20).
    chinese_mode: AtomicBool,
    /// Broadcast channel: `set_chinese_mode` publishes on actual flips so
    /// every connected client (wayland adapter, second GTK/Qt app) is woken
    /// to apply the new mode — a req→resp reply only reaches the client that
    /// sent the switch (e.g. the tray). See `subscribe_mode` + `handle_client`.
    mode_tx: watch::Sender<bool>,
    /// Shared active engine index for every client connection (KI-6). Like the
    /// zh/en mode, the engine is a machine property (fcitx/ibus single IME
    /// state): a tray right-click `NextEngine` must switch the engine the
    /// typing app uses, not just the tray's own connection. Each client keeps
    /// a `current` mirror, synced through `engine_tx` (see `subscribe_engine` +
    /// `handle_client`); the per-client live engine instances stay in
    /// `ClientState.slots` (B20).
    engine_index: AtomicUsize,
    engine_tx: watch::Sender<usize>,
}

impl ServerState {
    pub fn new_multi(slots: Vec<EngineSlot>) -> Self {
        let defaults: Vec<bool> = slots.iter().map(|s| s.switching_config.default_chinese).collect();
        let initial = defaults.first().copied().unwrap_or(false);
        // watch::channel starts with the current value; a fresh receiver sees
        // it via `borrow()` and only wakes on the *next* `send` (a flip).
        let (mode_tx, _rx) = watch::channel(initial);
        let (engine_tx, _erx) = watch::channel(0usize);
        Self {
            slots: RwLock::new(Some(slots)),
            defaults: RwLock::new(defaults),
            version: AtomicU64::new(1),
            chinese_mode: AtomicBool::new(initial),
            mode_tx,
            engine_index: AtomicUsize::new(0),
            engine_tx,
        }
    }

    /// An empty server: no engine bank yet, but the socket can already be
    /// bound and clients accepted. `hukiimed` uses this to drop the open-boot
    /// window where the socket did not exist until `load_slots()` finished —
    /// clients that connect during the brief `.cin`/`.toml` parse now queue on
    /// the listener and get a benign reply (see `process_message`) instead of
    /// `ECONNREFUSED`/a dropped connection, then are served normally once
    /// `install()` lands the bank.
    pub fn new_empty() -> Self {
        let (mode_tx, _rx) = watch::channel(false);
        let (engine_tx, _erx) = watch::channel(0usize);
        Self {
            slots: RwLock::new(None),
            defaults: RwLock::new(Vec::new()),
            version: AtomicU64::new(0),
            chinese_mode: AtomicBool::new(false),
            mode_tx,
            engine_index: AtomicUsize::new(0),
            engine_tx,
        }
    }

    pub fn chinese_mode(&self) -> bool {
        self.chinese_mode.load(Ordering::Relaxed)
    }

    /// Set the shared mode; publish on the watch channel **only when it
    /// actually flips** so idle clients are not woken for a no-op (B10).
    pub fn set_chinese_mode(&self, v: bool) {
        let prev = self.chinese_mode.load(Ordering::Relaxed);
        self.chinese_mode.store(v, Ordering::Relaxed);
        if prev != v {
            // Best-effort: if all receivers dropped the sender errors — ignore,
            // the AtomicBool already holds the authoritative value.
            let _ = self.mode_tx.send(v);
        }
    }

    /// A receiver a client task can `changed()`-await to learn about flips
    /// initiated by *other* clients (B35: wayland adapter sync gap).
    pub fn subscribe_mode(&self) -> watch::Receiver<bool> {
        self.mode_tx.subscribe()
    }

    /// The shared active engine index (KI-6). Always valid for the current
    /// bank: `install()` clamps it when the bank shrinks.
    pub fn engine_index(&self) -> usize {
        self.engine_index.load(Ordering::Relaxed)
    }

    /// Set the shared engine index; publish on the watch channel **only when
    /// it actually changes** so idle clients are not woken for a no-op
    /// (mirrors `set_chinese_mode`, KI-6).
    pub fn set_engine_index(&self, v: usize) {
        let prev = self.engine_index.swap(v, Ordering::Relaxed);
        if prev != v {
            // Best-effort: if all receivers dropped the sender errors — ignore,
            // the AtomicUsize already holds the authoritative value.
            let _ = self.engine_tx.send(v);
        }
    }

    /// A receiver a client task can `changed()`-await to learn about an
    /// engine switch initiated by *other* clients (KI-6: the tray right-click
    /// must switch the engine the typing app uses).
    pub fn subscribe_engine(&self) -> watch::Receiver<usize> {
        self.engine_tx.subscribe()
    }

    /// Hot-replace the engine bank (e.g. after engines.toml changed; hukiimed
    /// re-loaded it and calls this). Atomic: readers always see a complete set;
    /// active clients pick it up on their next `reload()` poll.
    pub fn install(&self, slots: Vec<EngineSlot>) {
        let defaults = slots.iter().map(|s| s.switching_config.default_chinese).collect();
        let n = slots.len();
        *self.defaults.write().unwrap() = defaults;
        *self.slots.write().unwrap() = Some(slots);
        self.version.fetch_add(1, Ordering::Relaxed);
        // KI-6: the shared engine index must stay valid for the new bank —
        // clamp it when the bank shrank, and publish so every client re-syncs.
        self.set_engine_index(self.engine_index.load(Ordering::Relaxed).min(n.saturating_sub(1)));
    }

    /// Snapshot of the current engine bank (empty before the first `install`).
    /// Each slot is copied into a fresh live instance (engines rebuilt to Idle).
    pub fn snapshot(&self) -> Vec<EngineSlot> {
        self.slots
            .read()
            .unwrap()
            .as_ref()
            .map(|slots| slots.iter().map(clone_slot).collect())
            .unwrap_or_default()
    }

    /// Current default zh/en mode per engine slot (index = engine index).
    pub fn defaults(&self) -> Vec<bool> {
        self.defaults.read().unwrap().clone()
    }
}

/// Clone one shared engine slot into a fresh live instance for a new
/// client connection (B20). The engine is rebuilt from its table/config
/// so it starts in the Idle state; config/ui/metadata are cheap clones.
fn clone_slot(slot: &EngineSlot) -> EngineSlot {
    EngineSlot {
        engine: slot.engine.clone_box(),
        switching_config: slot.switching_config.clone(),
        ui: slot.ui.clone(),
        ime_name: slot.ime_name.clone(),
        icon: slot.icon.clone(),
    }
}

/// Per-connection state (B20): each socket client owns its own composition
/// buffer, candidate list, page, and live engine instances. The zh/en mode
/// and the active engine index are NOT here — they are the shared
/// `ServerState.chinese_mode` / `ServerState.engine_index`, so every client
/// (typing app, tray poll, second window) agrees. `current` is this client's
/// mirror of the shared index, synced at connect, on `reload()`, and through
/// the `engine_tx` watch in `handle_client` (KI-6).
pub struct ClientState {
    /// Shared engine bank (hot-reloadable); `slots` is this client's live copy.
    pub shared: Arc<ServerState>,
    pub slots: Vec<EngineSlot>,
    pub current: usize,
    pub candidate_page: usize,
    pub all_candidates: Vec<String>,
    /// Bank version this client's `slots` were built from (hot reload sync).
    pub last_version: u64,
}

impl ClientState {
    pub fn new(shared: Arc<ServerState>) -> Self {
        let slots = shared.snapshot().iter().map(clone_slot).collect::<Vec<_>>();
        let version = shared.version.load(Ordering::Relaxed);
        let current = shared.engine_index().min(slots.len().saturating_sub(1));
        Self {
            shared,
            slots,
            current,
            candidate_page: 0,
            all_candidates: Vec::new(),
            last_version: version,
        }
    }

    /// Re-sync this client with the shared bank after a hot reload.
    /// The engine index is shared (KI-6), so the client re-reads it from
    /// `ServerState` (already clamped to the new bank by `install()`) while
    /// rebuilding every engine fresh from the newly loaded tables/configs.
    /// The zh/en mode is shared on `ServerState` too, so it is untouched by
    /// this per-client reload. Any leftover buffer is returned as
    /// `commit_text` for the caller to commit first (mirrors NextEngine).
    /// Returns `(reloaded, commit_text)`.
    pub fn reload(&mut self) -> (bool, Option<String>) {
        if self.last_version == self.shared.version.load(Ordering::Relaxed) {
            return (false, None);
        }
        let bank = self.shared.snapshot();
        if bank.is_empty() {
            return (false, None);
        }
        // A client that connected during the bind-then-load window (B37) has
        // an empty live slot set; there is no buffer to carry over, and
        // indexing `slots[current]` here would panic before the rebuild below.
        let commit_text = match self.slots.get(self.current) {
            Some(slot) if !slot.engine.buffer().is_empty() => {
                Some(slot.engine.buffer().iter().collect())
            }
            _ => None,
        };
        self.last_version = self.shared.version.load(Ordering::Relaxed);
        self.slots = bank.iter().map(clone_slot).collect();
        self.current = self.shared.engine_index().min(self.slots.len() - 1);
        (true, commit_text)
    }

    /// KI-6: the shared engine index changed (another connection ran
    /// `NextEngine` — e.g. the tray right-click). Switch this client's live
    /// engine to `idx`: commit the leftover buffer on the old engine first
    /// (mirrors the NextEngine reply), clear pagination, and return the push
    /// payload (`Commit? + EngineChanged + Config`) — the same shape as the
    /// hot-reload push. An out-of-range `idx` (this client's slots are stale
    /// before a hot reload lands) returns empty: `reload()` rebuilds and
    /// reports the switch instead.
    pub fn switch_to_engine(&mut self, idx: usize) -> Vec<ServerMessage> {
        if idx >= self.slots.len() {
            return Vec::new();
        }
        let mut msgs = Vec::new();
        if let Some(slot) = self.slots.get_mut(self.current) {
            let raw_buffer: String = slot.engine.buffer().iter().collect();
            slot.engine.reset();
            if !raw_buffer.is_empty() {
                msgs.push(ServerMessage::Commit { text: raw_buffer });
            }
        }
        self.current = idx;
        self.all_candidates.clear();
        self.candidate_page = 0;
        let slot = &self.slots[idx];
        msgs.push(ServerMessage::EngineChanged {
            index: idx,
            ime_name: slot.ime_name.clone(),
            chinese: self.shared.chinese_mode(),
            icon: slot.icon.clone(),
        });
        msgs.push(ServerMessage::Config {
            selkeys: slot.engine.selkeys().to_vec(),
            space_is_index0: slot.engine.space_is_index0(),
            candidate_layout_vertical: slot.ui.candidate_layout == CandidateLayout::Vertical,
            ime_name: slot.ime_name.clone(),
        });
        msgs
    }

    /// Clear the engine buffer and all pagination state.
    pub fn reset_composition(&mut self) {
        self.slots[self.current].engine.reset();
        self.all_candidates.clear();
        self.candidate_page = 0;
    }
}

#[cfg(unix)]
pub async fn run_server(shared: Arc<ServerState>, listener: tokio::net::UnixListener) -> anyhow::Result<()> {
    eprintln!("hukiime listening on: {}", crate::socket_path().display());
    loop {
        let (stream, _) = listener.accept().await?;
        let shared = Arc::clone(&shared);
        tokio::spawn(async move {
            if let Err(e) = handle_client(stream, shared).await {
                eprintln!("client connection error: {e}");
            }
        });
    }
}

#[cfg(windows)]
pub async fn run_server(shared: Arc<ServerState>, listener: tokio::net::TcpListener) -> anyhow::Result<()> {
    eprintln!("hukiime listening on tcp: 127.0.0.1:{}", crate::PORT);
    loop {
        let (stream, _) = listener.accept().await?;
        let shared = Arc::clone(&shared);
        tokio::spawn(async move {
            if let Err(e) = handle_client(stream, shared).await {
                eprintln!("client connection error: {e}");
            }
        });
    }
}

async fn handle_client<S>(stream: S, shared: Arc<ServerState>) -> anyhow::Result<()>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send,
{
    let (reader, mut writer) = tokio::io::split(stream);
    let mut lines = BufReader::new(reader).lines();
    eprintln!("client connected");
    // B20: each connection owns its live state; `shared` is the hot-
    // reloadable bank of engine definitions (snapshotted per client).
    let mut client = ClientState::new(Arc::clone(&shared));

    // Hot reload: the engine bank may change any time (engines.toml or a
    // sidecar .toml was edited, and hukiimed re-loaded it). We notice by
    // polling the shared version while waiting for the next client message —
    // the 500 ms timeout is the reload detection cadence.
    const RELOAD_POLL: std::time::Duration = std::time::Duration::from_millis(500);
    // B35: a client must learn about a zh/en flip initiated by *another*
    // client (e.g. the tray toggling while this adapter is the one typing).
    // `biased`: poll the mode channel first, so a pending flip is always
    // observed-and-sent before we sit on the 500 ms reload-poll wait —
    // `changed()` either resolves (we push) or is pending (we proceed), it is
    // never "ready but dropped", so no flip is lost.
    let mut mode_rx = client.shared.subscribe_mode();
    // KI-6: same broadcast pattern for the shared engine index — a
    // `NextEngine` from another connection (the tray right-click) must reach
    // the connection that is typing.
    let mut engine_rx = client.shared.subscribe_engine();
    loop {
        // The bank changed since this client last synced: re-apply it.
        // Commit the leftover buffer (mirrors NextEngine), notify the adapter,
        // and keep serving without a client request.
        let (reloaded, commit) = client.reload();
        if reloaded {
            let mut msgs: Vec<ServerMessage> = Vec::new();
            if let Some(text) = commit {
                msgs.push(ServerMessage::Commit { text });
            }
            msgs.push(ServerMessage::EngineChanged {
                index: client.current,
                ime_name: client.slots[client.current].ime_name.clone(),
                chinese: client.shared.chinese_mode(),
                icon: client.slots[client.current].icon.clone(),
            });
            msgs.push(ServerMessage::Config {
                selkeys: client.slots[client.current].engine.selkeys().to_vec(),
                space_is_index0: client.slots[client.current].engine.space_is_index0(),
                candidate_layout_vertical: client.slots[client.current].ui.candidate_layout == CandidateLayout::Vertical,
                ime_name: client.slots[client.current].ime_name.clone(),
            });
            // Push batch (is_reply=false): no `Reply` marker, so a client
            // reading its own reply applies this and keeps waiting.
            send_batch(&mut writer, msgs, false).await?;
            // The reload push already reported the (clamped) shared index —
            // consume any pending engine trigger so the select! arm below does
            // not push a second EngineChanged+Config for the same state.
            let _ = engine_rx.borrow_and_update();
            continue;
        }

        tokio::select! {
            biased;
            _ = mode_rx.changed() => {
                let new_mode = *mode_rx.borrow_and_update();
                // Push batch (is_reply=false): no `Reply` marker.
                send_batch(&mut writer, vec![ServerMessage::ModeChanged { chinese: new_mode }], false).await?;
            }
            _ = engine_rx.changed() => {
                let new_idx = *engine_rx.borrow_and_update();
                // KI-6: another connection switched the shared engine (tray
                // right-click / Ctrl+Shift elsewhere). Commit this client's
                // leftover buffer, switch its live engine, and push the new
                // Config — same shape as the hot-reload push. Out-of-range
                // (stale slots before a hot reload) is skipped: the reload()
                // at the loop top rebuilds and reports instead.
                let msgs = client.switch_to_engine(new_idx);
                if !msgs.is_empty() {
                    // Push batch (is_reply=false): no `Reply` marker.
                    send_batch(&mut writer, msgs, false).await?;
                }
            }
            line_res = tokio::time::timeout(RELOAD_POLL, lines.next_line()) => {
                match line_res {
                    Ok(Ok(Some(line))) => {
                        let msg: ClientMessage = match serde_json::from_str(&line) {
                            Ok(m) => m,
                            Err(e) => {
                                eprintln!("failed to parse message: {e}: {line}");
                                // Reply batch (is_reply=true) — client applies and stops.
                                send_batch(&mut writer, Vec::new(), true).await?;
                                continue;
                            }
                        };
                        let prev_mode = client.shared.chinese_mode();
                        let prev_engine = client.shared.engine_index();
                        let responses = process_message(msg, &mut client);
                        // B35: compute BEFORE send_batch moves `responses`.
                        let carried_mode =
                            responses.iter().any(|m| matches!(m, ServerMessage::ModeChanged { .. }));
                        // KI-6: same double-send guard for the engine index.
                        let carried_engine =
                            responses.iter().any(|m| matches!(m, ServerMessage::EngineChanged { .. }));
                        // Reply batch (is_reply=true): first line is `Reply`, so the
                        // client stops after this batch (pushes ahead of it are
                        // applied and kept waiting for — and never mistaken for —
                        // this reply).
                        send_batch(&mut writer, responses, true).await?;
                        // If this request flipped the shared zh/en mode AND the response
                        // batch already carried `ModeChanged` (SetChineseMode / NextEngine /
                        // Activate-FW), the watch channel also fired for this same flip.
                        // Consume it now, otherwise the select! loop below pushes a SECOND
                        // [ModeChanged, None] batch into this client's socket buffer and the
                        // client — which always reads until the first None sentinel — gets
                        // off by one response and every later request reads a response meant
                        // for a different request (permanent protocol desync). Deactivate-FW
                        // relies on the watch push (its response is only `Reset`), so only
                        // consume when the batch actually reported the mode.
                        if client.shared.chinese_mode() != prev_mode && carried_mode {
                            // Single call is enough: borrow_and_update advances the
                            // receiver to the latest published value, so the next
                            // `mode_rx.changed()` in select! is pending again.
                            let _ = mode_rx.borrow_and_update();
                        }
                        // KI-6: same rule for the shared engine index — the
                        // NextEngine reply already carried `EngineChanged`, so
                        // eat this client's own watch trigger (other clients
                        // still get their push).
                        if client.shared.engine_index() != prev_engine && carried_engine {
                            let _ = engine_rx.borrow_and_update();
                        }
                    }
                    Ok(Ok(None)) => break, // client closed
                    Ok(Err(e)) => return Err(e.into()),
                    Err(_) => continue, // poll timeout: re-check the bank / mode on top
                }
            }
        }
    }
    eprintln!("client disconnected");
    Ok(())
}

/// Send a batch followed by the `None` sentinel (protocol rule: every batch
/// ends with `{"type":"none"}` so clients can always break out of a read).
///
/// `is_reply` distinguishes the two kinds of batch so a client never confuses
/// a server-initiated **push** (tray mode flip, hot reload) with the **reply**
/// to its own request:
/// - reply batch:   `Reply, [payload...] , None`
/// - push batch:    `[payload...] , None`   (first line is not `Reply`)
///
/// A client reading its reply peeks each batch's first line: push → apply and
/// keep reading; `Reply`-led → this is the reply, stop. This removes the
/// off-by-one where a push batch queued ahead of a reply used to be consumed
/// as that request's response.
async fn send_batch<S>(writer: &mut S, msgs: Vec<ServerMessage>, is_reply: bool) -> anyhow::Result<()>
where
    S: tokio::io::AsyncWriteExt + Unpin,
{
    if is_reply {
        writer.write_all(b"{\"type\":\"reply\"}\n").await?;
    }
    for msg in msgs.into_iter().filter(|m| {
        !matches!(m, ServerMessage::None | ServerMessage::Reply)
    }) {
        let json = serde_json::to_string(&msg)?;
        writer.write_all(json.as_bytes()).await?;
        writer.write_all(b"\n").await?;
    }
    writer.write_all(b"{\"type\":\"none\"}\n").await?;
    Ok(())
}

const PAGE_SIZE: usize = 10;

fn page_candidates(all: &[String], page: usize) -> Vec<String> {
    let start = page * PAGE_SIZE;
    all.iter().skip(start).take(PAGE_SIZE).cloned().collect()
}

// state: per-connection state; each client's buffer/candidates/mode are
// fully independent (B20). No locking needed — one task owns one client.
fn process_message(msg: ClientMessage, state: &mut ClientState) -> Vec<ServerMessage> {
    // The engine bank is not loaded yet (a client connected during the brief
    // bind-then-load window; see `hukiimed` main + `ServerState::new_empty`).
    // There is no engine to serve — reply benignly for ANY message so the
    // client neither panics (no `slots[cur]`) nor desyncs. The client retries
    // (tray re-polls; the wayland adapter re-sends) and gets a real reply once
    // `install()` lands the bank. A lone `None` keeps the `reply/none` batch
    // invariant intact.
    if state.slots.is_empty() {
        return vec![ServerMessage::None];
    }

    // GetStatus: report the shared mode/engine (KI-6: the engine index is
    // shared, so the tray's poll reflects the engine the typing app uses).
    if msg == ClientMessage::GetStatus {
        let cur = state.shared.engine_index().min(state.slots.len() - 1);
        return vec![ServerMessage::Status {
            chinese: state.shared.chinese_mode(),
            engine_index: cur,
            ime_name: state.slots[cur].ime_name.clone(),
            icon: state.slots[cur].icon.clone(),
        }];
    }

    // GetEngines: return list of all loaded engines
    if msg == ClientMessage::GetEngines {
        let active_idx = state.shared.engine_index();
        let engines = state.slots.iter().enumerate().map(|(i, s)| EngineInfo {
            index: i,
            ime_name: s.ime_name.clone(),
            icon: s.icon.clone(),
            active: i == active_idx,
        }).collect();
        return vec![ServerMessage::EngineList { engines }];
    }

    // NextEngine: cycle EN → Engine[0] ZH → Engine[1] ZH → … → EN.
    // KI-6: the index is SHARED (like the zh/en mode from B35) — the cycle
    // advances the shared index, and every other connection picks it up
    // through the `engine_tx` watch push in `handle_client`.
    if msg == ClientMessage::NextEngine {
        // The leftover buffer lives on this client's live engine (`current`);
        // the cycle advances from the shared index.
        let cur = state.current;
        let shared_cur = state.shared.engine_index().min(state.slots.len() - 1);
        let chinese = state.shared.chinese_mode();

        // Commit any in-progress buffer before switching
        let raw_buffer: String = state.slots[cur].engine.buffer().iter().collect();
        state.reset_composition();

        let (next_idx, next_chinese) = if !chinese {
            // EN → Engine[0] in Chinese mode
            (0, true)
        } else if shared_cur + 1 < state.slots.len() {
            // ZH Engine[n] → ZH Engine[n+1]
            (shared_cur + 1, true)
        } else {
            // ZH last engine → EN, reset to Engine[0]
            (0, false)
        };

        state.current = next_idx;
        state.shared.set_engine_index(next_idx);
        state.shared.set_chinese_mode(next_chinese);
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

    let cur = state.current;

    // zh/en mode is SHARED across all clients (ServerState.chinese_mode). A
    // switch here — SetChineseMode (app/tray/Ctrl+Space) or the standalone
    // toggle key — applies to the whole daemon, so the tray's next poll sees
    // it. Same-value resend is a no-op (B10).
    let config = state.slots[cur].switching_config.clone();
    if let Some(new_mode) = detect_switch(&msg, &config, state.shared.chinese_mode()) {
        let raw_buffer: String = state.slots[cur].engine.buffer().iter().collect();
        state.reset_composition();
        state.shared.set_chinese_mode(new_mode);
        let mode_changed = ServerMessage::ModeChanged { chinese: new_mode };
        if !raw_buffer.is_empty() {
            return vec![ServerMessage::Commit { text: raw_buffer }, mode_changed];
        }
        return vec![mode_changed];
    }

    // Activate/Deactivate handled regardless of zh/en mode
    match &msg {
        ClientMessage::Activate => {
            state.reset_composition();
            // Framework style: activating an input field turns Chinese mode
            // ON (fcitx/ibus convention). Standalone leaves the shared mode
            // untouched.
            if config.style == SwitchingStyle::Framework {
                state.shared.set_chinese_mode(true);
            }
            return vec![
                ServerMessage::Reset,
                ServerMessage::ModeChanged { chinese: state.shared.chinese_mode() },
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
            // Framework style: deactivating turns Chinese mode OFF.
            if config.style == SwitchingStyle::Framework {
                state.shared.set_chinese_mode(false);
            }
            return vec![ServerMessage::Reset];
        }
        _ => {}
    }

    // English mode
    if !state.shared.chinese_mode() {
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
            // the control-key path below.) Unified rule across all 4 adapters:
            // adapters route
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
                ImeOutput::UpdatePreedit(text) => {
                    // B45: this buffer has no candidates, so the daemon must drop
                    // its own page list too. A stale `all_candidates` let the
                    // page>0 selkey interception below commit a character that
                    // belongs to a shorter buffer (the B3 class). Adapters need
                    // no new message: Wayland (lib.rs) and XIM already hide the
                    // window on `preedit`, and GTK3/Qt6 gained the same rule.
                    state.all_candidates.clear();
                    state.candidate_page = 0;
                    vec![ServerMessage::Preedit { text }]
                }
                ImeOutput::ShowCandidates(candidates) => {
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

#[cfg(test)]
mod tests {
    use super::*;
    use cin_parser::parse as parse_cin;
    use ime_core::TableEngine;
    use sidecar::parse as parse_sidecar;

    /// Build one shared (template) slot from a small test table.
    fn template_slot() -> EngineSlot {
        let cin = "\
%ename b20test
%cname B20
%selkey '[]-\\\"{}_
%keyname begin
a 甲
m 母
%keyname end
%chardef begin
m 乙
a' 丁
%chardef end
";
        let toml = "[switching]\nstyle = \"standalone\"\ntoggle_key = \"shift\"\ndefault_chinese = false\n[selection]\nspace_is_index0 = true\n";
        let table = parse_cin(cin).unwrap();
        let config = parse_sidecar(toml).unwrap();
        let mut switching = SwitchingConfig::default();
        switching.default_chinese = false;
        EngineSlot::new(
            Box::new(TableEngine::new(table, config)),
            switching,
            UiConfig::default(),
            "B20".to_string(),
            None,
        )
    }

    /// One shared template + two per-connection clients that share BOTH the
    /// (hot-reloadable) engine bank AND the zh/en mode — the exact shape
    /// `handle_client` builds. Both clients own independent buffers; the mode
    /// is the single `shared.chinese_mode`.
    fn two_clients() -> (Arc<ServerState>, ClientState, ClientState) {
        let shared = Arc::new(ServerState::new_multi(vec![template_slot()]));
        (
            shared.clone(),
            ClientState::new(shared.clone()),
            ClientState::new(shared),
        )
    }

    /// The same template engine under a different IME name (KI-6 multi-engine
    /// tests need to tell the engines apart in the replies).
    fn template_slot_named(name: &str) -> EngineSlot {
        let mut slot = template_slot();
        slot.ime_name = name.to_string();
        slot
    }

    /// B20 core: one client's in-progress composition must survive another
    /// client's Activate/reset. Old global ServerState wiped both.
    #[test]
    fn b20_client_a_buffer_survives_client_b_activate() {
        let (shared, mut a, mut b) = two_clients();
        shared.set_chinese_mode(true);

        // a: start composing 'a' (Composing, no candidates yet)
        let out = process_message(ClientMessage::KeyEvent { key: 'a', modifiers: Default::default() }, &mut a);
        assert!(out.iter().any(|m| matches!(m, ServerMessage::Preedit { .. })), "a should be composing: {out:?}");

        // b: Activate (focus gained) resets b — and must NOT touch a
        process_message(ClientMessage::Activate, &mut b);
        assert!(b.slots[0].engine.buffer().is_empty());

        assert_eq!(a.slots[0].engine.buffer(), &['a'], "a's buffer must be intact after b's Activate");

        // a can still finish the composition: ' is a selkey + valid extension → 丁
        let out = process_message(ClientMessage::KeyEvent { key: '\'', modifiers: Default::default() }, &mut a);
        assert!(out.iter().any(|m| matches!(m, ServerMessage::Commit { ref text } if text == "丁")), "a should commit 丁: {out:?}");
        assert!(b.slots[0].engine.buffer().is_empty(), "b stays idle");
    }

    /// zh/en mode is SHARED across clients (single IME state, like fcitx/ibus):
    /// switching b to Chinese flips a too, and (back in English) a's key
    /// commits a literal — both see the same global mode.
    #[test]
    fn b20_mode_is_shared() {
        let (_, mut a, mut b) = two_clients();
        assert!(!a.shared.chinese_mode());

        // b requests Chinese: the SHARED mode flips, a sees it too.
        let out = process_message(ClientMessage::SetChineseMode { chinese: true }, &mut b);
        assert!(out.iter().any(|m| matches!(m, ServerMessage::ModeChanged { chinese: true })), "{out:?}");
        assert!(a.shared.chinese_mode(), "shared mode must flip");

        // Same key 'a' now composes for BOTH clients (shared Chinese mode).
        let out_a = process_message(ClientMessage::KeyEvent { key: 'a', modifiers: Default::default() }, &mut a);
        assert!(out_a.iter().any(|m| matches!(m, ServerMessage::Preedit { .. })), "a composes (shared ZH): {out_a:?}");

        let out_b = process_message(ClientMessage::KeyEvent { key: 'a', modifiers: Default::default() }, &mut b);
        assert!(out_b.iter().any(|m| matches!(m, ServerMessage::Preedit { .. })), "b composes: {out_b:?}");
        assert_eq!(b.slots[0].engine.buffer(), &['a']);

        // Back to English (via a this time); a 'a' key now commits a literal
        // for both — the global mode is what each client reads.
        let _ = process_message(ClientMessage::SetChineseMode { chinese: false }, &mut a);
        assert!(!a.shared.chinese_mode());
        let out_a = process_message(ClientMessage::KeyEvent { key: 'a', modifiers: Default::default() }, &mut a);
        assert!(out_a.iter().any(|m| matches!(m, ServerMessage::Commit { ref text } if text == "a")), "English a commits literal: {out_a:?}");
    }

    /// KI-6: `NextEngine` advances the SHARED engine index (like the shared
    /// mode from B35), so a tray-connection switch is visible to the typing
    /// client: its `GetStatus` reports the new engine, and the watch-driven
    /// `switch_to_engine` sync moves its live engine to the new slot.
    #[test]
    fn ki6_next_engine_switches_the_shared_index() {
        let shared = Arc::new(ServerState::new_multi(vec![
            template_slot_named("A"),
            template_slot_named("B"),
        ]));
        let mut a = ClientState::new(Arc::clone(&shared)); // the typing app
        let mut b = ClientState::new(Arc::clone(&shared)); // the tray

        // b cycles: EN → A ZH → B ZH.
        process_message(ClientMessage::NextEngine, &mut b);
        assert!(shared.chinese_mode(), "EN → engine 0 in Chinese");
        assert_eq!(shared.engine_index(), 0);
        process_message(ClientMessage::NextEngine, &mut b);
        assert_eq!(shared.engine_index(), 1, "the shared index must advance");
        assert_eq!(b.current, 1);

        // a never sent NextEngine, yet its GetStatus reports the shared engine.
        let out = process_message(ClientMessage::GetStatus, &mut a);
        assert!(
            out.iter().any(|m| matches!(m, ServerMessage::Status { engine_index: 1, ref ime_name, .. } if ime_name == "B")),
            "a must see the shared engine B: {out:?}"
        );

        // a's engine_rx watch arm (handle_client) syncs its live engine.
        let push = a.switch_to_engine(shared.engine_index());
        assert_eq!(a.current, 1, "a's mirror follows the shared index");
        assert!(
            push.iter().any(|m| matches!(m, ServerMessage::EngineChanged { index: 1, ref ime_name, .. } if ime_name == "B")),
            "push must carry EngineChanged: {push:?}"
        );
        assert!(
            push.iter().any(|m| matches!(m, ServerMessage::Config { ref ime_name, .. } if ime_name == "B")),
            "push must carry the new Config: {push:?}"
        );
    }

    /// KI-6: the cross-client engine switch commits the typing client's own
    /// leftover buffer first (per-client buffer, B20 — mirrors the NextEngine
    /// reply), then clears the old engine.
    #[test]
    fn ki6_engine_switch_push_commits_leftover_buffer() {
        let shared = Arc::new(ServerState::new_multi(vec![
            template_slot_named("A"),
            template_slot_named("B"),
        ]));
        shared.set_chinese_mode(true);
        let mut a = ClientState::new(Arc::clone(&shared));

        // a composes 'a' on engine 0.
        let out = process_message(ClientMessage::KeyEvent { key: 'a', modifiers: Default::default() }, &mut a);
        assert!(out.iter().any(|m| matches!(m, ServerMessage::Preedit { .. })), "{out:?}");
        assert_eq!(a.slots[0].engine.buffer(), &['a']);

        // Another connection switches the shared engine 0 → 1.
        shared.set_engine_index(1);
        let push = a.switch_to_engine(shared.engine_index());
        assert!(
            push.iter().any(|m| matches!(m, ServerMessage::Commit { ref text } if text == "a")),
            "leftover buffer must be committed first: {push:?}"
        );
        assert!(a.slots[0].engine.buffer().is_empty(), "old engine cleared");
        assert_eq!(a.current, 1);
    }

    /// KI-6: `install()` keeps the shared engine index valid when the bank
    /// shrinks (hot reload removing engines must not leave a dangling index).
    #[test]
    fn ki6_install_clamps_shared_index() {
        let shared = ServerState::new_multi(vec![
            template_slot_named("A"),
            template_slot_named("B"),
            template_slot_named("C"),
        ]);
        shared.set_engine_index(2);
        assert_eq!(shared.engine_index(), 2);

        shared.install(vec![template_slot_named("A")]);
        assert_eq!(shared.engine_index(), 0, "index must clamp to the smaller bank");
    }

    /// Hot reload: after `install()` swaps the bank, `reload()` re-syncs the
    /// client — a leftover buffer is surfaced as commit text, the fresh engine
    /// starts Idle, and the shared zh/en mode is preserved across the reload.
    #[test]
    fn reload_preserves_mode_and_commits_leftover_buffer() {
        let shared = Arc::new(ServerState::new_multi(vec![template_slot()]));
        shared.set_chinese_mode(true);
        let mut client = ClientState::new(Arc::clone(&shared));

        // Leftover in-progress buffer from the pre-reload engine.
        let _ = process_message(ClientMessage::KeyEvent { key: 'a', modifiers: Default::default() }, &mut client);
        assert_eq!(client.slots[0].engine.buffer(), &['a']);

        // No reload yet: version unchanged.
        assert_eq!(client.reload(), (false, None));

        // Swap in the same-named engine with a different table: 'a' no longer
        // exists (only 'm'). install() bumps the version.
        let cin = "%ename b20test\n%cname B20\n%selkey '[]-\\\\\\\"{}_\n%keyname begin\nm 母\na 父\n%keyname end\n%chardef begin\nm 乙\n%chardef end\n";
        let table = parse_cin(cin).unwrap();
        let config = parse_sidecar("[switching]\nstyle = \"standalone\"\ntoggle_key = \"shift\"\ndefault_chinese = false\n[selection]\nspace_is_index0 = true\n").unwrap();
        shared.install(vec![EngineSlot::new(
            Box::new(TableEngine::new(table, config)),
            SwitchingConfig::default(),
            UiConfig::default(),
            "B20".to_string(),
            None,
        )]);

        let (reloaded, commit) = client.reload();
        assert!(reloaded);
        assert_eq!(commit.as_deref(), Some("a"), "leftover buffer must be committed");
        assert!(client.slots[0].engine.buffer().is_empty(), "fresh engine starts Idle");
        assert!(shared.chinese_mode(), "shared zh/en mode preserved across reload");
        // Reload is idempotent once in sync.
        assert_eq!(client.reload(), (false, None));
    }

    /// B37/N4: a client that connected during the bind-then-load window has
    /// EMPTY live slots. When `install()` later lands the bank, `reload()`
    /// must not panic on `slots[current]` — it has no buffer to carry over,
    /// rebuilds from the new bank, and the client starts serving normally.
    #[test]
    fn reload_from_empty_client_slots_does_not_panic() {
        let shared = Arc::new(ServerState::new_empty());
        let mut client = ClientState::new(Arc::clone(&shared));
        assert!(client.slots.is_empty(), "client built before install has no slots");

        // No bank yet: reload is a no-op even with a version bump absent.
        assert_eq!(client.reload(), (false, None));

        // The bank lands after the client connected (B37 early-bind window).
        shared.install(vec![template_slot()]);

        let (reloaded, commit) = client.reload();
        assert!(reloaded, "version bump must trigger the rebuild");
        assert_eq!(commit, None, "empty client slots have no buffer to commit");
        assert_eq!(client.slots.len(), 1, "client rebuilt from the new bank");

        // The rebuilt client serves normally.
        shared.set_chinese_mode(true);
        let out = process_message(ClientMessage::KeyEvent { key: 'a', modifiers: Default::default() }, &mut client);
        assert!(out.iter().any(|m| matches!(m, ServerMessage::Preedit { .. })), "rebuilt client composes: {out:?}");
    }

    // ───────────────────────── wire-format tests ─────────────────────────
    //
    // The fix for the off-by-one desync lives in the **shape** of the wire:
    // a reply batch is `Reply, [payload...], None`; a push batch has no
    // leading `Reply`. These tests assert that contract at the byte level.

    async fn read_wire(mut reader: impl tokio::io::AsyncRead + Unpin) -> Vec<String> {
        use tokio::io::AsyncReadExt;
        let mut buf = Vec::new();
        loop {
            let mut b = [0u8; 1];
            match reader.read(&mut b).await {
                Ok(0) => break,
                Ok(_) => buf.push(b[0]),
                Err(_) => break,
            }
        }
        String::from_utf8_lossy(&buf).lines().map(|s| s.to_string()).collect()
    }

    /// A batch sent with `is_reply=true` must begin with the `Reply` marker,
    /// then the payload, then the `None` sentinel — in that order.
    #[tokio::test]
    async fn reply_batch_wires_as_reply_marker_first() {
        use tokio::io::AsyncWriteExt;
        let (mut writer, reader) = tokio::io::duplex(65536);
        send_batch(&mut writer, vec![ServerMessage::ModeChanged { chinese: true }], true).await.unwrap();
        writer.shutdown().await.unwrap();
        let body = read_wire(reader).await.join("\n");

        let first = body.lines().next().unwrap_or("");
        let last = body.lines().next_back().unwrap_or("");
        assert!(first.contains("\"type\":\"reply\""), "first line must be Reply marker: {body:?}");
        assert!(body.contains("\"type\":\"mode_changed\""), "payload missing: {body:?}");
        assert!(last.contains("\"type\":\"none\""), "last line must be sentinel: {body:?}");
    }

    /// A batch sent with `is_reply=false` (push) must NOT begin with the
    /// Reply marker — its first line is the payload. This is what lets a
    /// client distinguish "push, apply and keep waiting" from "this is my
    /// reply, stop".
    #[tokio::test]
    async fn push_batch_wires_without_reply_marker() {
        use tokio::io::AsyncWriteExt;
        let (mut writer, reader) = tokio::io::duplex(65536);
        send_batch(&mut writer, vec![ServerMessage::ModeChanged { chinese: true }], false).await.unwrap();
        writer.shutdown().await.unwrap();
        let body = read_wire(reader).await.join("\n");

        let first = body.lines().next().unwrap_or("");
        let last = body.lines().next_back().unwrap_or("");
        assert!(!first.contains("\"type\":\"reply\""), "push must NOT lead with Reply: {body:?}");
        assert!(first.contains("\"type\":\"mode_changed\""), "first line should be payload: {body:?}");
        assert!(last.contains("\"type\":\"none\""), "last line must be sentinel: {body:?}");
    }

    /// B45: when the engine leaves a candidate list for the Composing state
    /// (a valid longer prefix with no entry of its own), the daemon must drop
    /// its own page list too. Old bug: `m` (12 candidates, paged to page 1)
    /// then `4` left `all_candidates` holding `m`'s list with `candidate_page`
    /// still 1, so the next selkey committed a character that belongs to `m`
    /// while the buffer was `m4` — the B3 class of error by a different route.
    #[test]
    fn update_preedit_clears_stale_page_candidates() {
        let cin = "\
%ename b45test
%cname B45
%selkey '[]-\\\"{}_
%keyname begin
m 母
4 四
a 甲
%keyname end
%chardef begin
m 乙01
m 乙02
m 乙03
m 乙04
m 乙05
m 乙06
m 乙07
m 乙08
m 乙09
m 乙10
m 乙11
m 乙12
m4a 丙
%chardef end
";
        let toml = "[selection]\nspace_is_index0 = true\n";
        let slot = EngineSlot::new(
            Box::new(TableEngine::new(parse_cin(cin).unwrap(), parse_sidecar(toml).unwrap())),
            SwitchingConfig::default(),
            UiConfig::default(),
            "B45".to_string(),
            None,
        );
        let shared = Arc::new(ServerState::new_multi(vec![slot]));
        shared.set_chinese_mode(true);
        let mut c = ClientState::new(shared);

        let press = |c: &mut ClientState, k: char| {
            process_message(ClientMessage::KeyEvent { key: k, modifiers: Default::default() }, c)
        };

        // `m` → 12 candidates (Ambiguous), then page down to page 1.
        let out = press(&mut c, 'm');
        assert!(out.iter().any(|m| matches!(m, ServerMessage::ShowCandidates { .. })),
                "`m` must show candidates: {out:?}");
        assert_eq!(c.all_candidates.len(), 12);
        process_message(ClientMessage::PageDown, &mut c);
        assert_eq!(c.candidate_page, 1, "must be on page 1");

        // `4` → `m4` is a valid longer prefix with NO entry: Composing, preedit only.
        let out = press(&mut c, '4');
        assert!(out.iter().any(|m| matches!(m, ServerMessage::Preedit { .. })),
                "`m4` must be Composing: {out:?}");
        assert!(c.all_candidates.is_empty(), "the page list must be dropped (B45)");
        assert_eq!(c.candidate_page, 0, "the page counter must be reset (B45)");

        // Old bug: page 1 + the stale 12-item list made this selkey commit
        // `m`'s 12th candidate. The engine swallows `'` and keeps `m4`.
        let out = press(&mut c, '\'');
        assert!(!out.iter().any(|m| matches!(m, ServerMessage::Commit { .. })),
                "must not commit a stale candidate: {out:?}");
        assert_eq!(c.slots[0].engine.buffer(), &['m', '4'], "buffer must survive");
    }
}
