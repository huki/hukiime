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

// ── Tests ─────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, MutexGuard};

    // config_dir()/tables_dir() resolve from HOME at call time, so these
    // tests point HOME at a private temp tree. HOME is process-global: every
    // test that touches it takes this lock (serializes them) and restores
    // the old value through a Drop guard even on panic.
    static HOME_LOCK: Mutex<()> = Mutex::new(());

    struct HomeGuard {
        _ser: MutexGuard<'static, ()>,
        old: Option<String>,
        home: PathBuf,
    }

    impl HomeGuard {
        fn new(tag: &str) -> Self {
            let ser = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let home = std::env::temp_dir().join(format!("hukiime-ctl-test-{tag}-{}", std::process::id()));
            std::fs::create_dir_all(&home).unwrap();
            let old = std::env::var("HOME").ok();
            std::env::set_var("HOME", &home);
            Self { _ser: ser, old, home }
        }
        fn config_dir(&self) -> PathBuf {
            self.home.join(".config").join("hukiime")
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

    fn fixture(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../cin-parser/tests/data")
            .join(name)
    }

    #[test]
    fn add_then_remove_round_trip() {
        let _h = HomeGuard::new("roundtrip");
        do_add(fixture("dayi3.cin"), None).unwrap();

        // The .cin was copied into the tables dir and registered.
        let cfg = load_engines().unwrap().expect("engines.toml written");
        assert_eq!(cfg.engine.len(), 1);
        let tables = sidecar::tables_dir().unwrap();
        assert_eq!(cfg.engine[0].cin, tables.join("dayi3.cin"));
        assert!(tables.join("dayi3.cin").exists());
        assert_eq!(cfg.engine[0].toml, None); // no toml => built-in defaults

        // Remove: entry gone, copied table file deleted, user's original kept.
        cmd_remove(0).unwrap();
        let cfg = load_engines().unwrap().unwrap();
        assert!(cfg.engine.is_empty());
        assert!(!tables.join("dayi3.cin").exists());
        assert!(fixture("dayi3.cin").exists());
    }

    #[test]
    fn add_rejects_duplicate_registration() {
        // B14: a blind re-run must not overwrite table files or append a
        // duplicate entry.
        let _h = HomeGuard::new("dup");
        do_add(fixture("dayi3.cin"), None).unwrap();
        let err = do_add(fixture("dayi3.cin"), None).unwrap_err().to_string();
        assert!(err.contains("already registered as engine [0]"), "got: {err}");
        assert_eq!(load_engines().unwrap().unwrap().engine.len(), 1);
    }

    #[test]
    fn remove_out_of_range_errors() {
        let _h = HomeGuard::new("range");
        let err = cmd_remove(0).unwrap_err().to_string();
        assert!(err.contains("out of range"), "got: {err}");
    }

    #[test]
    fn remove_never_deletes_files_outside_the_tables_dir() {
        // B14 guard: an entry whose .cin lives elsewhere (user's original)
        // is unregistered but the file itself survives.
        let h = HomeGuard::new("outside");
        let outside = h.home.join("original.cin");
        std::fs::copy(fixture("dayi3.cin"), &outside).unwrap();
        save_engines(&sidecar::EnginesConfig {
            engine: vec![EngineEntry { cin: outside.clone(), toml: None, icon: None }],
        })
        .unwrap();

        cmd_remove(0).unwrap();
        assert!(load_engines().unwrap().unwrap().engine.is_empty());
        assert!(outside.exists(), "files outside the tables dir must never be deleted");
    }

    #[test]
    fn remove_keeps_table_files_still_used_by_another_entry() {
        let h = HomeGuard::new("shared");
        let shared = h.config_dir().join("tables").join("dayi3.cin");
        std::fs::create_dir_all(shared.parent().unwrap()).unwrap();
        std::fs::copy(fixture("dayi3.cin"), &shared).unwrap();
        save_engines(&sidecar::EnginesConfig {
            engine: vec![
                EngineEntry { cin: shared.clone(), toml: None, icon: None },
                EngineEntry { cin: shared.clone(), toml: None, icon: None },
            ],
        })
        .unwrap();

        cmd_remove(0).unwrap();
        assert!(shared.exists(), "still referenced by engine [0] after removal");
        cmd_remove(0).unwrap();
        assert!(!shared.exists(), "last user gone -> table file cleaned up");
    }
}
