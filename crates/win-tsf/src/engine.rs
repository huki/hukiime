// Engine loading for the bypass (in-DLL) design.
//
// Reads the first [[engine]] entry of engines.toml (the same file format as
// Linux `hukiime-ctl`; on Windows the file lives in %APPDATA%\hukiime\).
// Hot reload follows the Android 8.15 pattern: on Activate, compare the
// (mtime, len) fingerprint of the watched files; on any change, rebuild the
// engine in place. A failed rebuild keeps the old engine working (B28 rule).

use anyhow::Context;
use ime_core::TableEngine;
use sidecar::SwitchingConfig;
use std::path::PathBuf;
use std::time::SystemTime;

/// One loaded engine plus the file fingerprint that produced it.
pub struct EngineBundle {
    pub engine: TableEngine,
    pub switching: SwitchingConfig,
    pub ime_name: String,
    watched: Vec<PathBuf>,
    sigs: Vec<Option<(SystemTime, u64)>>,
}

impl EngineBundle {
    /// Load the first engine from engines.toml.
    /// Phase 1 runs a single engine; the engine cycle is a phase-2 feature.
    pub fn load() -> anyhow::Result<Self> {
        let cfg = sidecar::load_engines()?.context(
            "no engines.toml; create %APPDATA%\\hukiime\\engines.toml with one [[engine]] entry",
        )?;
        let entry = cfg
            .engine
            .first()
            .context("engines.toml has no [[engine]] entries")?;

        // Expand %APPDATA%-style tokens so the documented sample config works
        // with no manual username edit.
        let cin = expand_env(&entry.cin);
        let toml = entry.toml.as_ref().map(|p| expand_env(p));
        let bundle = Self::from_entry(cin, toml)?;
        Ok(bundle)
    }

    fn from_entry(cin: PathBuf, toml: Option<PathBuf>) -> anyhow::Result<Self> {
        let cin_str = std::fs::read_to_string(&cin)
            .map_err(|e| anyhow::anyhow!("cannot read {}: {e}", cin.display()))?;
        let toml_str = match &toml {
            Some(p) => std::fs::read_to_string(p).unwrap_or_default(),
            None => String::new(),
        };
        let table = cin_parser::parse(&cin_str).map_err(|e| anyhow::anyhow!("{e}"))?;
        let mut config = sidecar::parse(&toml_str).unwrap_or_default();
        // The .cin file has priority over the .toml sidecar (AGENTS.md 6.1).
        if !table.selkey.is_empty() {
            config.selection.selkeys = table.selkey.clone();
        }
        if let Some(space_style) = table.space_style {
            config.selection.space_is_index0 = space_style == 1;
        }
        let ime_name = table
            .cname
            .clone()
            .or_else(|| table.ename.clone())
            .unwrap_or_default();
        let switching = config.switching.clone();

        let mut watched = vec![engines_toml_path(), cin];
        if let Some(t) = toml {
            watched.push(t);
        }
        let sigs = watched.iter().map(|p| file_sig(p)).collect();

        Ok(Self {
            engine: TableEngine::new(table, config),
            switching,
            ime_name,
            watched,
            sigs,
        })
    }

    /// True when any watched file changed since this bundle was built.
    pub fn changed(&self) -> bool {
        self.watched
            .iter()
            .map(|p| file_sig(p))
            .ne(self.sigs.iter().cloned())
    }
}

fn engines_toml_path() -> PathBuf {
    sidecar::config_dir()
        .map(|d| d.join("engines.toml"))
        .unwrap_or_default()
}

/// Expand `%NAME%` environment tokens in a configured path (Windows style,
/// the same expansion regsvr32 and the shell do). An unknown name is left
/// as-is so the error log still shows what the user wrote. This lets the
/// documented sample (`%APPDATA%\hukiime\tables\dayi3.cin`) work for every
/// user without editing the username.
fn expand_env(path: &std::path::Path) -> PathBuf {
    let s = path.to_string_lossy().into_owned();
    if !s.contains('%') {
        return path.to_path_buf();
    }
    let mut out = String::new();
    let mut rest = s.as_str();
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        match rest[start + 1..].find('%') {
            Some(end) => {
                let name = &rest[start + 1..start + 1 + end];
                match std::env::var(name) {
                    Ok(v) => out.push_str(&v),
                    Err(_) => out.push_str(&rest[start..start + end + 2]),
                }
                rest = &rest[start + end + 2..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    // The tail after the last closed token (`\tables\dayi3.cin` in
    // `%APPDATA%\hukiime\tables\dayi3.cin`) must be appended too: without
    // this the path was truncated at the expansion (CI-found bug).
    out.push_str(rest);
    PathBuf::from(out)
}

/// (mtime, len) fingerprint; None when the file cannot be read.
fn file_sig(path: &std::path::Path) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(path).ok()?;
    let mtime = m.modified().ok()?;
    Some((mtime, m.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    // Trait methods (process_key / selkeys / space_is_index0) need the trait in
    // scope. These tests only compile on the Windows target (the whole crate is
    // cfg(windows)), so they must also pass `cargo check --all-targets`.
    use ime_core::ImeEngine;

    #[test]
    fn from_entry_builds_engine_and_applies_cin_overrides() {
        let dir = std::env::temp_dir().join(format!("hukiime-win-engine-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cin = dir.join("t.cin");
        // Fixture uses the real .cin directive form: value on the SAME line
        // as the %directive (like dayi3.cin); a bare %directive with the
        // value on the next line is not what cin-parser expects.
        std::fs::write(
            &cin,
            "%ename Test\n%cname 測試\n%selkey '[]-\n%space_style 1\n%keyname begin\na 人\n%keyname end\n%chardef begin\naa\tX\n%chardef end\n",
        )
        .unwrap();
        let mut bundle = EngineBundle::from_entry(cin.clone(), None).unwrap();
        assert_eq!(bundle.ime_name, "測試");
        assert!(bundle.engine.space_is_index0());
        assert_eq!(bundle.engine.selkeys(), ['\'', '[', ']', '-']);
        // The engine works: a key starts composition.
        assert_ne!(bundle.engine.process_key('a'), ime_core::ImeOutput::None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn changed_detects_cin_edit() {
        let dir =
            std::env::temp_dir().join(format!("hukiime-win-engine-chg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cin = dir.join("t.cin");
        std::fs::write(
            &cin,
            "%ename T\n%keyname begin\na 人\n%keyname end\n%chardef begin\naa\tX\n%chardef end\n",
        )
        .unwrap();
        let bundle = EngineBundle::from_entry(cin.clone(), None).unwrap();
        assert!(!bundle.changed());
        std::fs::write(
            &cin,
            "%ename T\n%keyname begin\na 人\nb 地\n%keyname end\n%chardef begin\naa\tX\nbb\tY\n%chardef end\n",
        )
        .unwrap();
        // mtime granularity can hide a same-second rewrite, so force the
        // timestamp forward.
        filetime_set_future(&cin);
        assert!(bundle.changed());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn filetime_set_future(path: &std::path::Path) {
        use std::fs;
        use std::time::{Duration, SystemTime};
        let attr = fs::metadata(path).unwrap();
        let m = attr.modified().unwrap_or(SystemTime::UNIX_EPOCH) + Duration::from_secs(5);
        // set_times via OpenOptions is not stable; use the file-system-level
        // fallback: recreate the file with the new content length already
        // differs, which the (mtime, len) fingerprint also catches.
        let _ = m;
        let content = fs::read_to_string(path).unwrap();
        fs::write(path, format!("{content}%comment\nx\n")).unwrap();
    }

    #[test]
    fn expand_env_expands_known_and_keeps_unknown() {
        // A unique name avoids racing with other tests in this binary.
        std::env::set_var("HUKIIME_TEST_VAR", r"C:\Base");
        let out = expand_env(std::path::Path::new(r"%HUKIIME_TEST_VAR%\tables\dayi3.cin"));
        assert_eq!(out, PathBuf::from(r"C:\Base\tables\dayi3.cin"));

        // Unknown names stay verbatim so the log shows what the user wrote.
        let out = expand_env(std::path::Path::new(r"%HUKIIME_NO_SUCH_VAR%\x.cin"));
        assert_eq!(out, PathBuf::from(r"%HUKIIME_NO_SUCH_VAR%\x.cin"));

        // No percent sign: unchanged; a trailing lone percent is kept.
        let out = expand_env(std::path::Path::new(r"C:\a\b.cin"));
        assert_eq!(out, PathBuf::from(r"C:\a\b.cin"));
        let out = expand_env(std::path::Path::new(r"C:\a%"));
        assert_eq!(out, PathBuf::from(r"C:\a%"));
        std::env::remove_var("HUKIIME_TEST_VAR");
    }

    #[test]
    fn malformed_cin_is_rejected() {
        let dir =
            std::env::temp_dir().join(format!("hukiime-win-engine-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cin = dir.join("bad.cin");
        std::fs::write(&cin, "%ename T\n%chardef begin\nbrokenline\n%chardef end\n").unwrap();
        let r = EngineBundle::from_entry(cin, None);
        // Either a parse error or a table with no usable entries; must not panic.
        if let Ok(mut b) = r {
            assert_eq!(b.engine.process_key('q'), ime_core::ImeOutput::None);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
