use cin_parser::parse as parse_cin;
use crossterm::{
    cursor,
    event::{self, Event, KeyCode, KeyEvent, KeyModifiers},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, Clear, ClearType},
};
use ime_core::{ImeEngine, ImeOutput, TableEngine};
use sidecar::parse as parse_sidecar;
use std::{
    fs,
    io::{self, Write},
    path::PathBuf,
};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: hukiime-cli <path/to/input.cin> <path/to/input.toml>");
        std::process::exit(1);
    }

    let cin_path = PathBuf::from(&args[1]);
    let toml_path = PathBuf::from(&args[2]);

    let cin_str =
        fs::read_to_string(&cin_path).map_err(|e| anyhow::anyhow!("failed to read .cin: {e}"))?;
    let toml_str =
        fs::read_to_string(&toml_path).map_err(|e| anyhow::anyhow!("failed to read .toml: {e}"))?;

    let table = parse_cin(&cin_str).map_err(|e| anyhow::anyhow!("failed to parse .cin: {e}"))?;
    let config = parse_sidecar(&toml_str).map_err(|e| anyhow::anyhow!("failed to parse .toml: {e}"))?;

    let mut engine = TableEngine::new(table, config);
    let mut committed = String::new();

    enable_raw_mode()?;
    let mut stdout = io::stdout();

    println!("hukiime-cli (Ctrl+C to exit)");
    println!("committed:");
    println!("preedit:  ");
    println!("candidates:");

    loop {
        execute!(stdout, cursor::MoveTo(0, 1))?;
        print!("committed: {committed}");
        execute!(stdout, Clear(ClearType::UntilNewLine))?;

        execute!(stdout, cursor::MoveTo(0, 2))?;
        let preedit: String = engine
            .buffer()
            .iter()
            .map(|c: &char| c.to_string())
            .collect();
        print!("preedit:   {preedit}");
        execute!(stdout, Clear(ClearType::UntilNewLine))?;

        execute!(stdout, cursor::MoveTo(0, 3))?;
        let cands = engine.candidates();
        if cands.is_empty() {
            print!("candidates:");
        } else {
            let listed: Vec<String> = cands
                .iter()
                .enumerate()
                .map(|(i, c)| format!("{i}:{c}"))
                .collect();
            print!("candidates: {}", listed.join("  "));
        }
        execute!(stdout, Clear(ClearType::UntilNewLine))?;
        stdout.flush()?;

        if let Event::Key(KeyEvent {
            code, modifiers, ..
        }) = event::read()?
        {
            if code == KeyCode::Char('c') && modifiers.contains(KeyModifiers::CONTROL) {
                break;
            }

            let key = match code {
                KeyCode::Char(c) => c,
                KeyCode::Backspace => '\x08',
                KeyCode::Esc => '\x1b',
                KeyCode::Enter => '\n',
                _ => continue,
            };

            let key = if code == KeyCode::Char(' ') || code == KeyCode::Enter {
                ' '
            } else {
                key
            };

            let output = engine.process_key(key);
            match output {
                ImeOutput::Commit(word) => {
                    committed.push_str(&word);
                }
                ImeOutput::CommitAndCompose(text, next) => {
                    committed.push_str(&text);
                    match *next {
                        ImeOutput::Commit(t) => committed.push_str(&t),
                        ImeOutput::UpdatePreedit(_) => {}
                        ImeOutput::ShowCandidates(_) => {}
                        _ => {}
                    }
                }
                ImeOutput::Reset => {}
                ImeOutput::None => {}
                ImeOutput::UpdatePreedit(_) => {}
                ImeOutput::ShowCandidates(_) => {}
            }
        }
    }

    disable_raw_mode()?;
    println!("\ndone, committed: {committed}");
    Ok(())
}
