use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// IME behavior configuration (corresponds to a .toml sidecar file)
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct SidecarConfig {
    pub mode: ModeConfig,
    pub selection: SelectionConfig,
    pub commit: CommitConfig,
    pub switching: SwitchingConfig,
    pub ui: UiConfig,
}

/// UI display configuration
#[derive(Debug, Deserialize, Clone)]
#[serde(default)]
pub struct UiConfig {
    /// Candidate window layout: "horizontal" (default) or "vertical"
    pub candidate_layout: CandidateLayout,
}

#[derive(Debug, Deserialize, Default, PartialEq, Clone)]
#[serde(rename_all = "lowercase")]
pub enum CandidateLayout {
    #[default]
    Horizontal,
    Vertical,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self { candidate_layout: CandidateLayout::Horizontal }
    }
}

#[derive(Debug, Deserialize, Clone)]
#[serde(default)]
pub struct SwitchingConfig {
    /// standalone = IME manages zh/en switching itself
    /// framework  = switching is managed by an external framework
    pub style: SwitchingStyle,
    /// Toggle key: shift / ctrl+space
    pub toggle_key: ToggleKey,
    /// Whether to start in Chinese mode by default
    pub default_chinese: bool,
}

#[derive(Debug, Deserialize, Default, PartialEq, Clone)]
#[serde(rename_all = "snake_case")]
pub enum SwitchingStyle {
    #[default]
    Standalone,
    Framework,
}

#[derive(Debug, Deserialize, PartialEq, Clone)]
#[serde(rename_all = "snake_case")]
pub enum ToggleKey {
    Shift,
    CtrlSpace,
}

/// Mode key configuration
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ModeConfig {
    /// Key that enters extended mode, e.g. "=". None means no extended mode.
    pub mode_key: Option<char>,
}

/// Selection key configuration
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct SelectionConfig {
    /// Selection key list, index 0 = first selection key.
    /// Space is always index 0 when space_is_index0 is true.
    pub selkeys: Vec<char>,
    /// true  = space selects index 0, selkeys[0] selects index 1
    /// false = selkeys[0] selects index 0 (conventional IME behavior)
    pub space_is_index0: bool,
}

impl SelectionConfig {
    /// Convert a selkey list index to the actual candidate index.
    /// With space_is_index0, space takes slot 0 and selkeys shift by one.
    pub fn abs_index(&self, selkey_idx: usize) -> usize {
        abs_index(self.space_is_index0, selkey_idx)
    }
}

/// Free-function form for callers without a SelectionConfig instance.
pub fn abs_index(space_is_index0: bool, selkey_idx: usize) -> usize {
    if space_is_index0 { selkey_idx + 1 } else { selkey_idx }
}

/// Commit behavior configuration
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct CommitConfig {
    /// Auto-commit when there is only one candidate and no longer prefix
    pub auto_commit_single: bool,
}

impl Default for SidecarConfig {
    fn default() -> Self {
        Self {
            mode: ModeConfig::default(),
            selection: SelectionConfig::default(),
            commit: CommitConfig::default(),
            switching: SwitchingConfig::default(),
            ui: UiConfig::default(),
        }
    }
}

impl Default for ModeConfig {
    fn default() -> Self {
        Self { mode_key: None }
    }
}

impl Default for SelectionConfig {
    fn default() -> Self {
        Self {
            selkeys: vec!['\'', '[', ']', '-', '\\', '"', '{', '}', '_'],
            space_is_index0: false,
        }
    }
}

impl Default for CommitConfig {
    fn default() -> Self {
        Self {
            auto_commit_single: true,
        }
    }
}

impl Default for SwitchingConfig {
    fn default() -> Self {
        Self {
            style: SwitchingStyle::Standalone,
            toggle_key: ToggleKey::Shift,
            default_chinese: true,
        }
    }
}

// ── Multi-engine config (engines.toml) ────────────────────────────────────

/// One engine entry in engines.toml: [[engine]] table array.
#[derive(Debug, Serialize, Deserialize)]
pub struct EngineEntry {
    pub cin: PathBuf,
    /// Optional sidecar config; defaults to built-in defaults when omitted.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub toml: Option<PathBuf>,
    /// Icon stem (e.g. "dayi3" → looks for dayi3.png in icons dirs).
    pub icon: Option<String>,
}

/// Top-level structure of ~/.config/hukiime/engines.toml.
#[derive(Debug, Serialize, Deserialize, Default)]
pub struct EnginesConfig {
    #[serde(default)]
    pub engine: Vec<EngineEntry>,
}

pub fn config_dir() -> anyhow::Result<PathBuf> {
    #[cfg(windows)]
    {
        // Windows has no $HOME; %APPDATA% (Roaming AppData) is the standard
        // per-user config location (same role as ~/.config on Unix).
        let appdata = std::env::var("APPDATA").map_err(|_| {
            anyhow::anyhow!("APPDATA is not set; cannot locate %APPDATA%\\hukiime")
        })?;
        Ok(PathBuf::from(appdata).join("hukiime"))
    }
    #[cfg(not(windows))]
    {
        let home = std::env::var("HOME").map_err(|_| {
            anyhow::anyhow!("HOME is not set; cannot locate ~/.config/hukiime (refusing to fall back to /tmp)")
        })?;
        Ok(PathBuf::from(home).join(".config").join("hukiime"))
    }
}

pub fn tables_dir() -> anyhow::Result<PathBuf> {
    Ok(config_dir()?.join("tables"))
}

/// Directory where icon PNG files should be installed.
pub fn icons_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(dir) = config_dir() {
        dirs.push(dir.join("icons"));
    }
    dirs
}

pub fn load_engines() -> anyhow::Result<Option<EnginesConfig>> {
    let path = config_dir()?.join("engines.toml");
    if !path.exists() {
        return Ok(None);
    }
    let content = std::fs::read_to_string(&path)?;
    let config: EnginesConfig = toml::from_str(&content)?;
    Ok(Some(config))
}

pub fn save_engines(config: &EnginesConfig) -> anyhow::Result<()> {
    let dir = config_dir()?;
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("engines.toml");
    let content = toml::to_string(config).map_err(|e| anyhow::anyhow!("{e}"))?;
    std::fs::write(path, content)?;
    Ok(())
}

// ──────────────────────────────────────────────────────────────────────────

/// Parse a TOML string into a SidecarConfig.
pub fn parse(input: &str) -> Result<SidecarConfig, toml::de::Error> {
    toml::from_str(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dayi3_sidecar() {
        let toml_str = r#"
[mode]
mode_key = "="

[selection]
selkeys = ["'", "[", "]", "-", "\\"]
space_is_index0 = true

[commit]
auto_commit_single = true
"#;
        let config = parse(toml_str).unwrap();

        assert_eq!(config.mode.mode_key, Some('='));
        assert_eq!(config.selection.selkeys, vec!['\'', '[', ']', '-', '\\']);
        assert!(config.selection.space_is_index0);
        assert!(config.commit.auto_commit_single);
    }

    #[test]
    fn test_default_config() {
        let config = parse("").unwrap();
        assert!(config.mode.mode_key.is_none());
        assert!(!config.selection.space_is_index0);
        assert!(config.commit.auto_commit_single);
    }
}
