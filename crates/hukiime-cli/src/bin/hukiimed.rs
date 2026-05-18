use cin_parser::parse as parse_cin;
use hukiime_socket::server::{run_server, ServerState};
use ime_core::TableEngine;
use sidecar::parse as parse_sidecar;
use std::{
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: hukiimed <path/to/input.cin> <path/to/input.toml>");
        std::process::exit(1);
    }

    let cin_str = fs::read_to_string(PathBuf::from(&args[1]))?;
    let toml_str = fs::read_to_string(PathBuf::from(&args[2]))?;

    let table = parse_cin(&cin_str).map_err(|e| anyhow::anyhow!("{e}"))?;
    let mut config = parse_sidecar(&toml_str)?;
    if !table.selkey.is_empty() {
        config.selection.selkeys = table.selkey.clone();
    }
    if !table.endkey.is_empty() {
        config.selection.endkeys = table.endkey.clone();
    }
    if let Some(space_style) = table.space_style {
        config.selection.space_is_index0 = space_style == 1;
    }
    let switching_config = config.switching.clone();
    let ui_config = config.ui.clone();
    let ime_name = table.cname.clone()
        .or_else(|| table.ename.clone())
        .unwrap_or_default();
    let engine: Box<dyn ime_core::ImeEngine + Send> = Box::new(TableEngine::new(table, config));

    let state = Arc::new(Mutex::new(ServerState::new(engine, switching_config, ui_config, ime_name)));

    run_server(state).await
}
