use std::sync::{Arc, Mutex};
use std::time::Duration;
use cairo::{Context, Format, ImageSurface};
use hukiime_socket::{socket_path, ClientMessage, ServerMessage};
use zbus::{connection::Builder, interface, SignalContext};
use zbus::zvariant::OwnedObjectPath;

#[derive(Clone)]
struct TrayState {
    chinese: bool,
    connected: bool,
    engine_index: usize,
    ime_name: String,
    icon: Option<String>,
}

struct StatusNotifierItemImpl {
    state: Arc<Mutex<TrayState>>,
}

#[interface(name = "org.kde.StatusNotifierItem")]
impl StatusNotifierItemImpl {
    #[zbus(property)]
    fn category(&self) -> &str { "ApplicationStatus" }

    #[zbus(property)]
    fn id(&self) -> &str { "hukiime" }

    #[zbus(property)]
    fn title(&self) -> &str { "hukiime" }

    #[zbus(property)]
    fn status(&self) -> &str { "Active" }

    #[zbus(property)]
    fn window_id(&self) -> u32 { 0 }

    #[zbus(property)]
    fn icon_name(&self) -> &str { "" }

    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<(i32, i32, Vec<u8>)> {
        let s = self.state.lock().unwrap();
        vec![(22, 22, render_icon(&s))]
    }

    #[zbus(property)]
    fn overlay_icon_name(&self) -> &str { "" }

    #[zbus(property)]
    fn overlay_icon_pixmap(&self) -> Vec<(i32, i32, Vec<u8>)> { vec![] }

    #[zbus(property)]
    fn attention_icon_name(&self) -> &str { "" }

    #[zbus(property)]
    fn attention_icon_pixmap(&self) -> Vec<(i32, i32, Vec<u8>)> { vec![] }

    #[zbus(property)]
    fn attention_movie_name(&self) -> &str { "" }

    #[zbus(property)]
    fn tool_tip(&self) -> (String, Vec<(i32, i32, Vec<u8>)>, String, String) {
        let s = self.state.lock().unwrap();
        let desc = if !s.connected {
            "hukiime: not connected".to_string()
        } else if s.chinese {
            format!("hukiime: Chinese mode ({})", s.ime_name)
        } else {
            format!("hukiime: English mode ({})", s.ime_name)
        };
        (String::new(), vec![], "hukiime".to_string(), desc)
    }

    #[zbus(property)]
    fn item_is_menu(&self) -> bool { false }

    #[zbus(property)]
    fn menu(&self) -> OwnedObjectPath {
        OwnedObjectPath::try_from("/").unwrap()
    }

    /// Left-click: toggle Chinese/English
    async fn activate(&self, _x: i32, _y: i32) {
        let chinese = self.state.lock().unwrap().chinese;
        let _ = send_daemon_msg(ClientMessage::SetChineseMode { chinese: !chinese }).await;
    }

    async fn secondary_activate(&self, _x: i32, _y: i32) {}

    /// Right-click: cycle engines
    async fn context_menu(&self, _x: i32, _y: i32) {
        let _ = send_daemon_msg(ClientMessage::NextEngine).await;
    }

    async fn scroll(&self, _delta: i32, _orientation: String) {}

    #[zbus(signal)]
    async fn new_title(signal_ctx: &SignalContext<'_>) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn new_icon(signal_ctx: &SignalContext<'_>) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn new_attention_icon(signal_ctx: &SignalContext<'_>) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn new_overlay_icon(signal_ctx: &SignalContext<'_>) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn new_tool_tip(signal_ctx: &SignalContext<'_>) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn new_status(signal_ctx: &SignalContext<'_>, status: String) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "org.kde.StatusNotifierWatcher",
    default_service = "org.kde.StatusNotifierWatcher",
    default_path = "/StatusNotifierWatcher"
)]
trait StatusNotifierWatcher {
    fn register_status_notifier_item(&self, service: &str) -> zbus::Result<()>;
}

// ── Icon rendering ────────────────────────────────────────────────────────

fn render_icon(state: &TrayState) -> Vec<u8> {
    if !state.connected {
        return render_text_icon(false, false);
    }
    // Choose icon stem: "en" for English, engine icon for Chinese
    let stem = if !state.chinese {
        "en".to_string()
    } else {
        state.icon.clone().unwrap_or_default()
    };
    if !stem.is_empty() {
        if let Some(data) = load_png_icon(&stem) {
            return data;
        }
    }
    render_text_icon(state.chinese, state.connected)
}

fn load_png_icon(stem: &str) -> Option<Vec<u8>> {
    let candidates: Vec<_> = sidecar::icons_dirs()
        .into_iter()
        .map(|d| d.join(format!("{stem}.png")))
        .collect();
    for path in &candidates {
        if let Ok(mut f) = std::fs::File::open(path) {
            if let Ok(src) = ImageSurface::create_from_png(&mut f) {
                if let Some(data) = scale_to_argb(src) {
                    return Some(data);
                }
            }
        }
    }
    None
}

fn scale_to_argb(src: ImageSurface) -> Option<Vec<u8>> {
    const SIZE: i32 = 22;
    let mut out = ImageSurface::create(Format::ARgb32, SIZE, SIZE).ok()?;
    {
        let cr = Context::new(&out).ok()?;
        let sw = src.width() as f64;
        let sh = src.height() as f64;
        if sw > 0.0 && sh > 0.0 {
            cr.scale(SIZE as f64 / sw, SIZE as f64 / sh);
        }
        cr.set_source_surface(&src, 0.0, 0.0).ok()?;
        cr.paint().ok()?;
    }
    out.flush();
    let data = out.data().ok()?;
    // Cairo ARGB32 LE (B,G,R,A) → SNI BE (A,R,G,B)
    Some(data.chunks_exact(4).flat_map(|p| [p[3], p[2], p[1], p[0]]).collect())
}

fn render_text_icon(chinese: bool, connected: bool) -> Vec<u8> {
    const SIZE: i32 = 22;
    let mut surf = ImageSurface::create(Format::ARgb32, SIZE, SIZE).unwrap();
    {
        let cr = Context::new(&surf).unwrap();
        if !connected {
            cr.set_source_rgba(0.55, 0.1, 0.1, 0.95);
        } else if chinese {
            cr.set_source_rgba(0.1, 0.25, 0.55, 0.95);
        } else {
            cr.set_source_rgba(0.22, 0.22, 0.22, 0.95);
        }
        cr.paint().ok();
        cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
        let (font, size, text): (&str, f64, &str) = if !connected {
            ("sans-serif", 15.0, "?")
        } else if chinese {
            ("Noto Sans CJK TC", 14.0, "中")
        } else {
            ("sans-serif", 11.0, "EN")
        };
        cr.select_font_face(font, cairo::FontSlant::Normal, cairo::FontWeight::Bold);
        cr.set_font_size(size);
        if let Ok(ext) = cr.text_extents(text) {
            let x = (SIZE as f64 - ext.width()) / 2.0 - ext.x_bearing();
            let y = (SIZE as f64 - ext.height()) / 2.0 - ext.y_bearing();
            cr.move_to(x, y);
            cr.show_text(text).ok();
        }
    }
    surf.flush();
    let data = surf.data().unwrap();
    data.chunks_exact(4).flat_map(|p| [p[3], p[2], p[1], p[0]]).collect()
}

// ── Daemon communication ──────────────────────────────────────────────────

async fn send_daemon_msg(msg: ClientMessage) -> anyhow::Result<()> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixStream;

    let stream = tokio::time::timeout(
        Duration::from_millis(500),
        UnixStream::connect(socket_path()),
    ).await??;
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    let json = serde_json::to_string(&msg)?;
    write_half.write_all(json.as_bytes()).await?;
    write_half.write_all(b"\n").await?;
    write_half.flush().await?;
    // Drain until None sentinel
    let mut line = String::new();
    loop {
        line.clear();
        match tokio::time::timeout(Duration::from_millis(500), reader.read_line(&mut line)).await {
            Ok(Ok(0)) | Err(_) => break,
            Ok(Err(_)) => break,
            Ok(Ok(_)) => {
                if matches!(
                    serde_json::from_str::<ServerMessage>(line.trim()),
                    Ok(ServerMessage::None)
                ) {
                    break;
                }
            }
        }
    }
    Ok(())
}

async fn query_status() -> anyhow::Result<TrayState> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixStream;

    let stream = tokio::time::timeout(
        Duration::from_millis(500),
        UnixStream::connect(socket_path()),
    ).await??;
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    let msg = serde_json::to_string(&ClientMessage::GetStatus)?;
    write_half.write_all(msg.as_bytes()).await?;
    write_half.write_all(b"\n").await?;
    write_half.flush().await?;

    let mut line = String::new();
    loop {
        line.clear();
        tokio::time::timeout(Duration::from_millis(500), reader.read_line(&mut line)).await??;
        match serde_json::from_str::<ServerMessage>(line.trim())? {
            ServerMessage::Status { chinese, engine_index, ime_name, icon } => {
                return Ok(TrayState { chinese, connected: true, engine_index, ime_name, icon });
            }
            ServerMessage::None => break,
            _ => {}
        }
    }
    anyhow::bail!("no status in response")
}

/// Tray state shown while the daemon socket is unreachable (pre-first-query,
/// or after a poll failure): `connected:false` → the red "?" glyph.
fn disconnected_state() -> TrayState {
    TrayState {
        chinese: false,
        connected: false,
        engine_index: 0,
        ime_name: String::new(),
        icon: None,
    }
}

// ── Main ──────────────────────────────────────────────────────────────────

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let state = Arc::new(Mutex::new(disconnected_state()));
    let sni_name = format!("org.kde.StatusNotifierItem-{}-1", std::process::id());

    let conn = Builder::session()?
        .name(sni_name.as_str())?
        .serve_at("/StatusNotifierItem", StatusNotifierItemImpl { state: state.clone() })?
        .build()
        .await?;

    // Fix 1: read the daemon's real state *before* registering with the SNI
    // watcher. Previously the tray registered first — waybar/waybar-equivalent
    // fetches `icon_pixmap` as soon as the item appears, and at that moment the
    // shared state was still the initial `connected:false`, so the first visible
    // frame was always the red "?" — only after the poll loop's first 250 ms tick
    // (and the daemon's socket was up) did it flip to 中/EN. A bounded retry here
    // covers the open-boot race (compositor's tray host ready, daemon still
    // binding/loading); by the time we register, the icon already reflects the
    // daemon. If the daemon is genuinely down it keeps the "?" (the intended
    // "not connected" warning), and the poll loop below recovers it.
    for attempt in 0..8 {
        match query_status().await {
            Ok(ns) => { *state.lock().unwrap() = ns; break; }
            Err(_) => {
                *state.lock().unwrap() = disconnected_state();
                if attempt + 1 != 8 {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            }
        }
    }

    let watcher = StatusNotifierWatcherProxy::new(&conn).await?;
    // Retry registration until the tray host (e.g. waybar) is ready.
    let mut registered = false;
    for attempt in 1..=20 {
        match watcher.register_status_notifier_item(&sni_name).await {
            Ok(_) => { registered = true; break; }
            Err(_) => {
                if attempt == 20 {
                    eprintln!("hukiime-tray: StatusNotifierWatcher not available after 20 attempts");
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
    let _ = registered;

    // Poll daemon status and emit NewIcon/NewToolTip on change
    let state_bg = state.clone();
    let conn_bg = conn.clone();
    tokio::spawn(async move {
        loop {
            let new_state = match query_status().await {
                Ok(s) => s,
                Err(_) => disconnected_state(),
            };

            let changed = {
                let mut s = state_bg.lock().unwrap();
                let c = s.chinese != new_state.chinese
                    || s.connected != new_state.connected
                    || s.engine_index != new_state.engine_index
                    || s.icon != new_state.icon;
                *s = new_state;
                c
            };

            if changed {
                if let Ok(iface) = conn_bg
                    .object_server()
                    .interface::<_, StatusNotifierItemImpl>("/StatusNotifierItem")
                    .await
                {
                    let e = iface.signal_context();
                    let _ = StatusNotifierItemImpl::new_icon(e).await;
                    let _ = StatusNotifierItemImpl::new_tool_tip(e).await;
                }
            }

            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    });

    loop {
        tokio::time::sleep(Duration::from_secs(3600)).await;
    }
}
