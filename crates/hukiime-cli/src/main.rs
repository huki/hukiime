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
    // 讀取 .cin 和 .toml 路徑（命令列參數）
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("用法：hukiime-cli <path/to/input.cin> <path/to/input.toml>");
        std::process::exit(1);
    }

    let cin_path = PathBuf::from(&args[1]);
    let toml_path = PathBuf::from(&args[2]);

    let cin_str =
        fs::read_to_string(&cin_path).map_err(|e| anyhow::anyhow!("讀取 .cin 失敗：{e}"))?;
    let toml_str =
        fs::read_to_string(&toml_path).map_err(|e| anyhow::anyhow!("讀取 .toml 失敗：{e}"))?;

    let table = parse_cin(&cin_str).map_err(|e| anyhow::anyhow!("解析 .cin 失敗：{e}"))?;
    let config = parse_sidecar(&toml_str).map_err(|e| anyhow::anyhow!("解析 .toml 失敗：{e}"))?;

    let mut engine = TableEngine::new(table, config);
    let mut committed = String::new();

    enable_raw_mode()?;
    let mut stdout = io::stdout();

    println!("hukiime-cli 啟動（Ctrl+C 離開）");
    println!("已送出：");
    println!("組字區：");
    println!("候選字：");

    loop {
        // 重新繪製畫面
        execute!(stdout, cursor::MoveTo(0, 1))?;
        print!("已送出：{committed}");
        execute!(stdout, Clear(ClearType::UntilNewLine))?;

        execute!(stdout, cursor::MoveTo(0, 2))?;
        let preedit: String = engine
            .buffer()
            .iter()
            .map(|c: &char| c.to_string())
            .collect();
        print!("組字區：{preedit}");
        execute!(stdout, Clear(ClearType::UntilNewLine))?;

        execute!(stdout, cursor::MoveTo(0, 3))?;
        let cands = engine.candidates();
        if cands.is_empty() {
            print!("候選字：");
        } else {
            let listed: Vec<String> = cands
                .iter()
                .enumerate()
                .map(|(i, c)| format!("{i}:{c}"))
                .collect();
            print!("候選字：{}", listed.join("  "));
        }
        execute!(stdout, Clear(ClearType::UntilNewLine))?;
        stdout.flush()?;

        // 讀取按鍵
        if let Event::Key(KeyEvent {
            code, modifiers, ..
        }) = event::read()?
        {
            // Ctrl+C 離開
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

            // 空白鍵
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
                    // 處理 next output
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
    println!("\n離開，最終送出：{committed}");
    Ok(())
}
