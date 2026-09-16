use sidecar::{icons_dirs, load_engines, save_engines, EngineEntry};
use std::path::{Path, PathBuf};

// ── File picker ───────────────────────────────────────────────────────────

/// Open a file dialog via zenity (which uses the XDG portal internally on modern systems).
async fn pick_file(title: &str) -> anyhow::Result<PathBuf> {
    let output = tokio::process::Command::new("zenity")
        .arg("--file-selection")
        .arg(format!("--title={title}"))
        .output()
        .await
        .map_err(|e| anyhow::anyhow!("zenity not found: {e}\nInstall with: sudo apt install zenity"))?;

    if !output.status.success() {
        anyhow::bail!("file chooser cancelled");
    }

    let path_str = String::from_utf8(output.stdout)
        .map_err(|e| anyhow::anyhow!("invalid path from zenity: {e}"))?;
    Ok(PathBuf::from(path_str.trim()))
}

// ── Commands ──────────────────────────────────────────────────────────────

fn cmd_list() -> anyhow::Result<()> {
    match load_engines()? {
        None => {
            println!("No engines configured.");
            println!("Use 'hukiime-ctl add <cin> <toml>' or 'hukiime-ctl add --portal' to add one.");
        }
        Some(cfg) if cfg.engine.is_empty() => {
            println!("engines.toml exists but has no engines.");
        }
        Some(cfg) => {
            println!("Configured engines ({}):", cfg.engine.len());
            for (i, e) in cfg.engine.iter().enumerate() {
                let icon = e.icon.as_deref().unwrap_or("(none)");
                let toml_str = e.toml.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "(no toml)".to_string());
                println!("  [{i}] {} | {} | icon: {icon}", e.cin.display(), toml_str);
            }
            println!("\nRestart hukiimed to apply any recent changes.");
        }
    }
    Ok(())
}

fn do_add(cin: PathBuf, toml: Option<PathBuf>) -> anyhow::Result<()> {
    let cin = cin.canonicalize().unwrap_or(cin);
    let toml = toml.map(|p| p.canonicalize().unwrap_or(p));

    let tables_dir = sidecar::tables_dir()?;
    let cin_dest = tables_dir.join(cin.file_name().ok_or_else(|| anyhow::anyhow!("invalid cin path"))?);
    let toml_dest = match &toml {
        Some(src) => Some(tables_dir.join(src.file_name().ok_or_else(|| anyhow::anyhow!("invalid toml path"))?)),
        None => None,
    };

    // Reject re-registering the same table: a blind re-run would overwrite the installed
    // .cin/.toml and append a duplicate engine entry
    let existing = load_engines()?.unwrap_or_default();
    if let Some(i) = existing.engine.iter().position(|e| e.cin == cin_dest) {
        anyhow::bail!(
            "already registered as engine [{i}] ({}); use `hukiime-ctl remove {i}` first",
            cin_dest.display()
        );
    }

    std::fs::create_dir_all(&tables_dir)?;

    // Copy .cin into tables dir
    std::fs::copy(&cin, &cin_dest)
        .map_err(|e| anyhow::anyhow!("failed to copy {}: {e}", cin.display()))?;

    // Copy .toml into tables dir (optional)
    if let (Some(src), Some(dest)) = (&toml, &toml_dest) {
        std::fs::copy(src, dest)
            .map_err(|e| anyhow::anyhow!("failed to copy {}: {e}", src.display()))?;
    }

    // Auto-detect icon stem from .cin filename
    let icon = cin_dest.file_stem()
        .and_then(|s| s.to_str())
        .and_then(|stem| {
            for dir in icons_dirs() {
                if dir.join(format!("{stem}.png")).exists() {
                    return Some(stem.to_string());
                }
            }
            None
        });

    let mut cfg = load_engines()?.unwrap_or_default();
    cfg.engine.push(EngineEntry { cin: cin_dest.clone(), toml: toml_dest, icon });
    save_engines(&cfg)?;

    println!("Added: {}", cin_dest.display());
    println!("Restart hukiimed for changes to take effect.");
    Ok(())
}

async fn cmd_add_portal() -> anyhow::Result<()> {
    let cin = pick_file("Select .cin input table").await
        .map_err(|e| anyhow::anyhow!("Picker failed: {e}"))?;
    let toml = pick_file("Select .toml sidecar config (cancel to skip)").await.ok();
    do_add(cin, toml)
}

fn cmd_remove(index: usize) -> anyhow::Result<()> {
    let mut cfg = load_engines()?.unwrap_or_default();
    if index >= cfg.engine.len() {
        anyhow::bail!("index {index} out of range (have {} engines)", cfg.engine.len());
    }
    let removed = cfg.engine.remove(index);
    save_engines(&cfg)?;

    // Clean up leftover table files in the tables dir, but only when no other registered
    // engine still references the same path; never delete files outside the tables dir
    // (e.g. the user's original .cin)
    let tables_dir = sidecar::tables_dir()?;
    let still_used = |p: &Path| cfg.engine.iter().any(|e| e.cin.as_path() == p || e.toml.as_deref() == Some(p));
    for path in [Some(removed.cin.as_path()), removed.toml.as_deref()].into_iter().flatten() {
        if !path.starts_with(&tables_dir) || still_used(path) {
            continue;
        }
        match std::fs::remove_file(path) {
            Ok(()) => println!("  deleted: {}", path.display()),
            Err(e) => println!("  ! could not delete {}: {e}", path.display()),
        }
    }

    println!("Removed: {}", removed.cin.display());
    println!("Restart hukiimed for changes to take effect.");
    Ok(())
}

fn usage() {
    eprintln!("Usage:");
    eprintln!("  hukiime-ctl list");
    eprintln!("  hukiime-ctl add <cin-path> [toml-path]");
    eprintln!("  hukiime-ctl add --portal   (requires zenity; toml optional)");
    eprintln!("  hukiime-ctl remove <index>");
}

// ── Entry point ───────────────────────────────────────────────────────────

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("list") => cmd_list()?,
        Some("add") => {
            if args.get(2).map(|s| s == "--portal").unwrap_or(false) {
                cmd_add_portal().await?;
            } else if args.len() >= 3 {
                let toml = args.get(3).map(PathBuf::from);
                do_add(PathBuf::from(&args[2]), toml)?;
            } else {
                usage();
                std::process::exit(1);
            }
        }
        Some("remove") => {
            if let Some(n) = args.get(2).and_then(|s| s.parse::<usize>().ok()) {
                cmd_remove(n)?;
            } else {
                usage();
                std::process::exit(1);
            }
        }
        _ => {
            usage();
            std::process::exit(1);
        }
    }
    Ok(())
}
