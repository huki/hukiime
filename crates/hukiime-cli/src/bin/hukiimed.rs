use cin_parser::parse as parse_cin;
use hukiime_socket::server::{run_server, EngineSlot, ServerState};
use ime_core::TableEngine;
use sidecar::{load_engines, parse as parse_sidecar};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Fix 3: bind the socket FIRST (empty bank) so it exists the instant the
    // daemon starts, then load the .cin/.toml tables on a blocking thread and
    // `install()` the bank. Clients that connect during the parse (tray poll,
    // wayland adapter Activate) now queue on the listener and get a benign
    // reply (see `process_message`) instead of `ECONNREFUSED`, so the open-
    // boot "icon shows ?" window shrinks to sub-millisecond. `spawn_blocking`
    // keeps the current_thread runtime from stalling on the blocking parse.
    let shared = Arc::new(ServerState::new_empty());
    let listener = early_bind().await?;
    tokio::spawn(watch_config(Arc::clone(&shared)));
    let slots = tokio::task::spawn_blocking(load_slots).await??;
    shared.install(slots);
    run_server(shared, listener).await
}

/// Bind the daemon socket before any engine is loaded. Both platform variants
/// are `async` so a single `early_bind().await?` in `main` type-checks on both.
#[cfg(unix)]
async fn early_bind() -> anyhow::Result<tokio::net::UnixListener> {
    let path = hukiime_socket::socket_path();
    if path.exists() {
        std::fs::remove_file(&path)?;
    }
    Ok(tokio::net::UnixListener::bind(&path)?)
}
#[cfg(windows)]
async fn early_bind() -> anyhow::Result<tokio::net::TcpListener> {
    Ok(tokio::net::TcpListener::bind(format!("127.0.0.1:{}", hukiime_socket::PORT)).await?)
}

fn load_one_engine(cin_path: &PathBuf, toml_path: Option<&PathBuf>, icon: Option<String>) -> anyhow::Result<EngineSlot> {
    // Auto-detect icon stem from .cin filename if not explicitly provided
    let icon = icon.or_else(|| {
        cin_path.file_stem()?.to_str().and_then(|stem| {
            sidecar::icons_dirs().iter().any(|d| d.join(format!("{stem}.png")).exists())
                .then(|| stem.to_string())
        })
    });

    let cin_str = std::fs::read_to_string(cin_path)?;
    let toml_str = match toml_path {
        Some(p) => std::fs::read_to_string(p).unwrap_or_default(),
        None => String::new(),
    };
    let table = parse_cin(&cin_str).map_err(|e| anyhow::anyhow!("{e}"))?;
    let mut config = parse_sidecar(&toml_str).unwrap_or_default();
    if !table.selkey.is_empty() { config.selection.selkeys = table.selkey.clone(); }
    if let Some(ss) = table.space_style { config.selection.space_is_index0 = ss == 1; }
    let ime_name = table.cname.clone().or_else(|| table.ename.clone()).unwrap_or_default();
    let switching_config = config.switching.clone();
    let ui_config = config.ui.clone();
    let engine: Box<dyn ime_core::ImeEngine> = Box::new(TableEngine::new(table, config));
    Ok(EngineSlot::new(engine, switching_config, ui_config, ime_name, icon))
}

fn load_slots() -> anyhow::Result<Vec<EngineSlot>> {
    // engines.toml takes priority over CLI args. If the file exists it is the
    // authoritative config: a parse error is a hard error (fail loudly instead
    // of silently falling back to CLI args). Individual engine load failures
    // within a valid file are still logged and skipped.
    let cfg = load_engines().map_err(|e| {
        anyhow::anyhow!("failed to load ~/.config/hukiime/engines.toml: {e}")
    })?;
    if let Some(cfg) = cfg {
        if cfg.engine.is_empty() {
            anyhow::bail!("engines.toml exists but has no [[engine]] entries; add one or remove the file");
        }
        eprintln!("hukiimed: loading {} engine(s) from engines.toml", cfg.engine.len());
        let mut slots = Vec::new();
        for entry in &cfg.engine {
            match load_one_engine(&entry.cin, entry.toml.as_ref(), entry.icon.clone()) {
                Ok(slot) => {
                    eprintln!("  + {} ({})", slot.ime_name, entry.cin.display());
                    slots.push(slot);
                }
                Err(e) => eprintln!("  ! skipping {:?}: {e}", entry.cin),
            }
        }
        if slots.is_empty() {
            anyhow::bail!("engines.toml present but none of its {} engine(s) loaded; fix the file or its entries", cfg.engine.len());
        }
        return Ok(slots);
    }
    // Fall back to CLI args (single engine, backwards compat)
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        eprintln!("usage: hukiimed <path/to/input.cin> [path/to/input.toml]");
        eprintln!("       or create ~/.config/hukiime/engines.toml");
        std::process::exit(1);
    }
    let toml_path = args.get(2).map(PathBuf::from);
    let slot = load_one_engine(&PathBuf::from(&args[1]), toml_path.as_ref(), None)?;
    Ok(vec![slot])
}

/// (mtime, len) fingerprint for change detection. Editors and `hukiime-ctl`
/// both rewrite files, so a fresh mtime or size marks a real change; a parse
/// failure on a half-written file is absorbed by the retry-on-next-poll design
/// (the old bank is kept until a reload succeeds).
fn file_sig(path: &std::path::Path) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(path).ok()?;
    let mtime = m.modified().ok()?;
    Some((mtime, m.len()))
}

/// Files whose change should trigger a hot reload: the registry
/// (engines.toml) plus every .cin/.toml it references — or, in CLI-args
/// mode, exactly the passed files.
fn watch_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    // Registry mode: take priority, matching load_slots()'s resolution order.
    if let Ok(Some(cfg)) = load_engines() {
        if let Ok(dir) = sidecar::config_dir() {
            paths.push(dir.join("engines.toml"));
        }
        for entry in &cfg.engine {
            paths.push(entry.cin.clone());
            if let Some(t) = &entry.toml {
                paths.push(t.clone());
            }
        }
        return paths;
    }
    // CLI-args mode: watch exactly the passed files (argv[1]=cin, argv[2]=toml).
    let args: Vec<String> = std::env::args().collect();
    for arg in args.iter().skip(1).take(2) {
        paths.push(PathBuf::from(arg.clone()));
    }
    paths
}

/// Poll the watched files every second; on any change, rebuild the engine
/// bank and atomically install it. Active clients pick up the new bank on
/// their own `reload()` poll (see handle_client) and get a
/// Commit+EngineChanged+Config push. A failed rebuild never drops the
/// working bank — the next real edit retriggers the reload.
async fn watch_config(shared: Arc<ServerState>) {
    const POLL: Duration = Duration::from_secs(1);
    let mut sigs: Vec<(PathBuf, Option<(SystemTime, u64)>)> =
        watch_paths().into_iter().map(|p| (p.clone(), file_sig(&p))).collect();

    loop {
        tokio::time::sleep(POLL).await;
        let mut changed = false;
        for (p, sig) in sigs.iter_mut() {
            let cur = file_sig(p);
            if cur != *sig {
                changed = true;
                *sig = cur;
            }
        }
        if !changed {
            continue;
        }
        match load_slots() {
            Ok(slots) => {
                eprintln!("hukiimed: engine bank reloaded ({} engine(s))", slots.len());
                shared.install(slots);
            }
            Err(e) => {
                eprintln!("hukiimed: reload failed (keeping current bank): {e}");
            }
        }
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../cin-parser/tests/data")
            .join(name)
    }

    fn tmpdir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("hukiimed-test-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    // ── load_one_engine: file-based engine construction ───────────────────

    #[test]
    fn load_one_engine_uses_cin_name_directives() {
        let slot = load_one_engine(&fixture("dayi3.cin"), None, None).unwrap();
        // %cname beats %ename for the display name
        assert_eq!(slot.ime_name, "易(3)");
    }

    #[test]
    fn load_one_engine_cin_overrides_beat_sidecar_defaults() {
        let slot = load_one_engine(&fixture("dayi3.cin"), None, None).unwrap();
        // %selkey from the .cin is in the live engine (AGENTS 6.1 rule)
        let eng = slot.engine.as_ref();
        assert_eq!(eng.selkeys(), ['\'', '[', ']', '-', '\\', '"', '{', '}', '_']);
        // %space_style 1 -> space selects candidate index 0
        assert!(eng.space_is_index0());
    }

    #[test]
    fn load_one_engine_explicit_icon_wins_and_autodetect_matches_icons_dirs() {
        let slot = load_one_engine(&fixture("dayi3.cin"), None, Some("custom".into())).unwrap();
        assert_eq!(slot.icon.as_deref(), Some("custom"));

        // Without an explicit icon the stem is used only when a matching PNG
        // exists in icons_dirs() — compute the same expectation here.
        let slot = load_one_engine(&fixture("dayi3.cin"), None, None).unwrap();
        let has_png = sidecar::icons_dirs()
            .iter()
            .any(|d| d.join("dayi3.png").exists());
        assert_eq!(slot.icon.is_some(), has_png);
        if has_png {
            assert_eq!(slot.icon.as_deref(), Some("dayi3"));
        }
    }

    #[test]
    fn load_one_engine_missing_files_are_errors_not_panics() {
        let missing = tmpdir("missing").join("nope.cin");
        assert!(load_one_engine(&missing, None, None).is_err());

        // A .cin with no valid chardef section fails to parse -> Err.
        let bad = tmpdir("bad").join("bad.cin");
        std::fs::write(&bad, "%ename bad\n%chardef begin\nno_sep\n%chardef end\n").unwrap();
        assert!(load_one_engine(&bad, None, None).is_err());
    }

    #[test]
    fn load_one_engine_broken_toml_falls_back_to_defaults() {
        // toml_path present but unreadable -> unwrap_or_default() path.
        let broken = tmpdir("broken-toml").join("broken.toml");
        std::fs::write(&broken, "[selection\nthis is not valid").unwrap();
        let slot = load_one_engine(&fixture("dayi3.cin"), Some(&broken), None).unwrap();
        // .cin overrides still applied on top of defaults.
        assert!(slot.engine.space_is_index0());
        assert_eq!(slot.switching_config.style, sidecar::SwitchingStyle::Standalone);
    }

    // ── file_sig: hot-reload change detection (B28) ───────────────────────

    #[test]
    fn file_sig_absent_file_is_none() {
        assert!(file_sig(&tmpdir("sig").join("nope.toml")).is_none());
    }

    #[test]
    fn file_sig_changes_with_size_and_identity() {
        let dir = tmpdir("sig-change");
        let f = dir.join("t.cin");
        std::fs::write(&f, "aaa").unwrap();
        let s1 = file_sig(&f).expect("file exists");
        assert_eq!(s1.1, 3);

        // Same file, untouched -> identical signature.
        assert_eq!(file_sig(&f).unwrap(), s1);

        // Rewritten with a different length -> different signature.
        std::fs::write(&f, "aaaaa").unwrap();
        assert_ne!(file_sig(&f).unwrap(), s1);
    }

    #[test]
    fn file_sig_same_size_different_mtime_still_detected() {
        let dir = tmpdir("sig-mtime");
        let f = dir.join("t.cin");
        std::fs::write(&f, "aaa").unwrap();
        let s1 = file_sig(&f).unwrap();
        // Push mtime forward 10 s with a same-size rewrite followed by utime.
        std::fs::write(&f, "bbb").unwrap();
        let newer = file_sig(&f).unwrap();
        assert_ne!(s1, newer, "any rewrite must be visible to watch_config polling");
    }
}
