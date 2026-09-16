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
