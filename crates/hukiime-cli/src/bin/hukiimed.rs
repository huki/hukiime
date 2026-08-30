use cin_parser::parse as parse_cin;
use hukiime_socket::server::{run_server, EngineSlot, ServerState};
use ime_core::TableEngine;
use sidecar::{load_engines, parse as parse_sidecar};
use std::{path::PathBuf, sync::{Arc, Mutex}};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let slots = load_slots()?;
    let state = Arc::new(Mutex::new(ServerState::new_multi(slots)));
    run_server(state).await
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
        Some(p) => std::fs::read_to_string(p)?,
        None => String::new(),
    };
    let table = parse_cin(&cin_str).map_err(|e| anyhow::anyhow!("{e}"))?;
    let mut config = parse_sidecar(&toml_str)?;
    if !table.selkey.is_empty() { config.selection.selkeys = table.selkey.clone(); }
    if let Some(ss) = table.space_style { config.selection.space_is_index0 = ss == 1; }
    let ime_name = table.cname.clone().or_else(|| table.ename.clone()).unwrap_or_default();
    let switching_config = config.switching.clone();
    let ui_config = config.ui.clone();
    let engine: Box<dyn ime_core::ImeEngine + Send> = Box::new(TableEngine::new(table, config));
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
