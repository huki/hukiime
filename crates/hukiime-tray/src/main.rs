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

// ── Tests ─────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    const ICON_LEN: usize = 22 * 22 * 4;

    /// SNI pixels are big-endian (A,R,G,B) in the returned buffer.
    fn px(data: &[u8], i: usize) -> [u8; 4] {
        [data[i * 4], data[i * 4 + 1], data[i * 4 + 2], data[i * 4 + 3]]
    }

    // ── render_text_icon: size + background color per state ──────────────

    #[test]
    fn text_icon_is_22x22_opaque() {
        for (chinese, connected) in [(true, true), (false, true), (false, false)] {
            let d = render_text_icon(chinese, connected);
            assert_eq!(d.len(), ICON_LEN);
            // Corners are background: alpha nearly opaque.
            assert!(px(&d, 0)[0] > 200, "background must be opaque");
        }
    }

    #[test]
    fn text_icon_background_color_distinguishes_states() {
        let dis = render_text_icon(false, false);
        let zh = render_text_icon(true, true);
        let en = render_text_icon(false, true);
        let (p_dis, p_zh, p_en) = (px(&dis, 0), px(&zh, 0), px(&en, 0));
        // disconnected: red dominant (B37 boot frame)
        assert!(p_dis[1] > 100 && p_dis[2] < 60 && p_dis[3] < 60, "got {p_dis:?}");
        // chinese: blue dominant
        assert!(p_zh[3] > 100 && p_zh[1] < 60, "got {p_zh:?}");
        // english: neutral gray
        assert!(p_en[1].abs_diff(p_en[2]) < 8 && p_en[2].abs_diff(p_en[3]) < 8, "got {p_en:?}");
    }

    #[test]
    fn text_icons_differ_across_all_three_states() {
        let dis = render_text_icon(false, false);
        let zh = render_text_icon(true, true);
        let en = render_text_icon(false, true);
        assert_ne!(dis, zh);
        assert_ne!(zh, en);
        assert_ne!(dis, en);
    }

    // ── scale_to_argb ─────────────────────────────────────────────────────

    fn solid_surface(w: i32, h: i32, r: f64, g: f64, b: f64) -> ImageSurface {
        let s = ImageSurface::create(Format::ARgb32, w, h).unwrap();
        {
            let cr = Context::new(&s).unwrap();
            cr.set_source_rgba(r, g, b, 1.0);
            cr.paint().unwrap();
        }
        s
    }

    #[test]
    fn scale_to_argb_resizes_to_22_and_swaps_to_be() {
        let src = solid_surface(44, 44, 1.0, 0.0, 0.0);
        let out = scale_to_argb(src).unwrap();
        assert_eq!(out.len(), ICON_LEN);
        let p = px(&out, 0);
        assert!(p[0] > 250 && p[1] > 250 && p[2] < 5 && p[3] < 5, "red in BE order: {p:?}");
    }

    // ── load_png_icon + icon search dirs (HOME-scoped) ───────────────────
    //
    // icons_dirs() resolves from HOME at call time; serialize env-mutating
    // tests on one lock and restore HOME through a Drop guard.

    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct HomeGuard {
        _ser: std::sync::MutexGuard<'static, ()>,
        old: Option<String>,
        home: std::path::PathBuf,
    }

    impl HomeGuard {
        fn new(tag: &str) -> Self {
            let ser = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let home = std::env::temp_dir().join(format!("hukiime-tray-test-{tag}-{}", std::process::id()));
            std::fs::create_dir_all(home.join(".config/hukiime/icons")).unwrap();
            let old = std::env::var("HOME").ok();
            std::env::set_var("HOME", &home);
            Self { _ser: ser, old, home }
        }
        fn icons_dir(&self) -> std::path::PathBuf {
            self.home.join(".config/hukiime/icons")
        }
    }

    impl Drop for HomeGuard {
        fn drop(&mut self) {
            match &self.old {
                Some(v) => std::env::set_var("HOME", v),
                None => std::env::remove_var("HOME"),
            }
            std::fs::remove_dir_all(&self.home).ok();
        }
    }

    #[test]
    fn load_png_icon_finds_and_scales_installed_png() {
        let h = HomeGuard::new("png");
        assert!(load_png_icon("x").is_none(), "nothing installed yet");

        let src = solid_surface(44, 44, 1.0, 0.0, 0.0);
        let mut f = std::fs::File::create(h.icons_dir().join("x.png")).unwrap();
        src.write_to_png(&mut f).unwrap();
        drop(f);

        let got = load_png_icon("x").expect("installed PNG must load");
        assert_eq!(got.len(), ICON_LEN, "scaled to 22x22");
        let expected = scale_to_argb(solid_surface(44, 44, 1.0, 0.0, 0.0)).unwrap();
        assert_eq!(got, expected);
    }

    #[test]
    fn render_icon_uses_png_when_present_else_text_fallback() {
        let h = HomeGuard::new("render");
        let state = TrayState {
            chinese: true,
            connected: true,
            engine_index: 0,
            ime_name: "易(3)".into(),
            icon: Some("x".into()),
        };
        // No PNG installed -> text fallback.
        assert_eq!(render_icon(&state), render_text_icon(true, true));

        let src = solid_surface(44, 44, 1.0, 0.0, 0.0);
        let mut f = std::fs::File::create(h.icons_dir().join("x.png")).unwrap();
        src.write_to_png(&mut f).unwrap();
        drop(f);
        assert_eq!(render_icon(&state), scale_to_argb(solid_surface(44, 44, 1.0, 0.0, 0.0)).unwrap());
    }

    #[test]
    fn render_icon_english_mode_uses_en_stem() {
        let h = HomeGuard::new("en-stem");
        let src = solid_surface(44, 44, 0.0, 1.0, 0.0);
        let mut f = std::fs::File::create(h.icons_dir().join("en.png")).unwrap();
        src.write_to_png(&mut f).unwrap();
        drop(f);

        let state = TrayState {
            chinese: false,
            connected: true,
            engine_index: 0,
            ime_name: String::new(),
            icon: Some("x".into()), // icon is engine-specific; English mode must use "en"
        };
        assert_eq!(render_icon(&state), scale_to_argb(solid_surface(44, 44, 0.0, 1.0, 0.0)).unwrap());
    }

    #[test]
    fn render_icon_disconnected_always_shows_red_question_glyph() {
        // B37: this is the only place the red "?" is drawn; a disconnected
        // state must short-circuit before any PNG lookup.
        let state = disconnected_state();
        assert_eq!(render_icon(&state), render_text_icon(false, false));
        assert!(!state.connected && !state.chinese && state.icon.is_none());
    }

    // ── query_status: one-shot GetStatus handshake over a fake daemon ────
    //
    // These tests mutate HUKIIME_SOCKET (a different variable from the
    // HOME-scoped tests above), so they serialize on their own async-aware
    // lock instead of the std ENV_LOCK — a std MutexGuard must not be held
    // across an .await point.

    static SOCKET_ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[tokio::test]
    async fn query_status_parses_a_fake_daemon_status_batch() {
        // HUKIIME_SOCKET redirects socket_path(); the fake answers with the
        // B36 reply batch [reply, status, none] the daemon really sends.
        let _ser = SOCKET_ENV_LOCK.lock().await;
        let dir = std::env::temp_dir().join(format!("hukiime-tray-sock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.sock");
        let old = std::env::var("HUKIIME_SOCKET").ok();
        std::env::set_var("HUKIIME_SOCKET", &path);

        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            use tokio::io::AsyncWriteExt;
            let msg = "{\"type\":\"reply\"}\n\
                       {\"type\":\"status\",\"chinese\":true,\"engine_index\":1,\"ime_name\":\"易(3)\",\"icon\":\"dayi3\"}\n\
                       {\"type\":\"none\"}\n";
            stream.write_all(msg.as_bytes()).await.unwrap();
            stream.flush().await.unwrap();
        });

        let st = query_status().await.expect("fake daemon answers GetStatus");
        server.await.unwrap();

        match &old {
            Some(v) => std::env::set_var("HUKIIME_SOCKET", v),
            None => std::env::remove_var("HUKIIME_SOCKET"),
        }
        std::fs::remove_dir_all(&dir).ok();

        assert!(st.connected && st.chinese);
        assert_eq!(st.engine_index, 1);
        assert_eq!(st.ime_name, "易(3)");
        assert_eq!(st.icon.as_deref(), Some("dayi3"));
    }

    #[tokio::test]
    async fn query_status_fails_when_no_daemon_listens() {
        let _ser = SOCKET_ENV_LOCK.lock().await;
        let old = std::env::var("HUKIIME_SOCKET").ok();
        // A path with no listener anywhere: connect fails (or times out).
        std::env::set_var("HUKIIME_SOCKET", "/nonexistent-dir-xyz/hukiime.sock");
        let res = query_status().await;
        match &old {
            Some(v) => std::env::set_var("HUKIIME_SOCKET", v),
            None => std::env::remove_var("HUKIIME_SOCKET"),
        }
        assert!(res.is_err(), "poll failure must surface so main keeps the red ? icon");
    }
}
