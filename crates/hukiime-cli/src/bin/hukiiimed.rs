use cin_parser::parse as parse_cin;
use ime_core::TableEngine;
use sidecar::parse as parse_sidecar;
use hukiime_socket::server::{run_server, ServerState};
use std::{fs, path::PathBuf, sync::{Arc, Mutex}};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("用法：hukiiimed <path/to/input.cin> <path/to/input.toml>");
        std::process::exit(1);
    }

    let cin_str = fs::read_to_string(PathBuf::from(&args[1]))?;
    let toml_str = fs::read_to_string(PathBuf::from(&args[2]))?;

    let table = parse_cin(&cin_str)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let config = parse_sidecar(&toml_str)?;

    let switching_config = config.switching.clone();
    let engine: Box<dyn ime_core::ImeEngine + Send> =
        Box::new(TableEngine::new(table, config));

    let state = Arc::new(Mutex::new(
        ServerState::new(engine, switching_config)
    ));

    run_server(state).await
}