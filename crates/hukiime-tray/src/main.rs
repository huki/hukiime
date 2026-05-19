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
        vec![(22, 22, render_icon(s.chinese, s.connected))]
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
            "hukiime: 未連線"
        } else if s.chinese {
            "hukiime: 中文模式"
        } else {
            "hukiime: 英文模式"
        };
        (String::new(), vec![], "hukiime".to_string(), desc.to_string())
    }

    #[zbus(property)]
    fn item_is_menu(&self) -> bool { false }

    #[zbus(property)]
    fn menu(&self) -> OwnedObjectPath {
        OwnedObjectPath::try_from("/").unwrap()
    }

    async fn activate(&self, _x: i32, _y: i32) {}
    async fn secondary_activate(&self, _x: i32, _y: i32) {}
    async fn context_menu(&self, _x: i32, _y: i32) {}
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

fn render_icon(chinese: bool, connected: bool) -> Vec<u8> {
    const SIZE: i32 = 22;
    let mut surf = ImageSurface::create(Format::ARgb32, SIZE, SIZE).unwrap();
    {
        let cr = Context::new(&surf).unwrap();

        // Background colour: blue=Chinese, grey=English, red=disconnected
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
    // Convert Cairo ARGB32 little-endian (B,G,R,A) → SNI big-endian (A,R,G,B)
    data.chunks_exact(4).flat_map(|p| [p[3], p[2], p[1], p[0]]).collect()
}

async fn query_mode() -> anyhow::Result<bool> {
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
            ServerMessage::Status { chinese } => return Ok(chinese),
            ServerMessage::None => break,
            _ => {}
        }
    }
    anyhow::bail!("no status in response")
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let state = Arc::new(Mutex::new(TrayState { chinese: false, connected: false }));
    let sni_name = format!("org.kde.StatusNotifierItem-{}-1", std::process::id());

    let conn = Builder::session()?
        .name(sni_name.as_str())?
        .serve_at("/StatusNotifierItem", StatusNotifierItemImpl { state: state.clone() })?
        .build()
        .await?;

    // Register with the StatusNotifierWatcher (provided by waybar/eww tray)
    let watcher = StatusNotifierWatcherProxy::new(&conn).await?;
    if let Err(e) = watcher.register_status_notifier_item(&sni_name).await {
        eprintln!("hukiime-tray: StatusNotifierWatcher not available ({e}); is waybar running?");
    }

    // Poll hukiime daemon mode and emit NewIcon / NewToolTip on change
    let state_bg = state.clone();
    let conn_bg = conn.clone();
    tokio::spawn(async move {
        loop {
            let (chinese, connected) = match query_mode().await {
                Ok(c) => (c, true),
                Err(_) => (false, false),
            };

            let changed = {
                let mut s = state_bg.lock().unwrap();
                let c = s.chinese != chinese || s.connected != connected;
                s.chinese = chinese;
                s.connected = connected;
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

    // Keep process alive
    loop {
        tokio::time::sleep(Duration::from_secs(3600)).await;
    }
}
