use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// IME behavior configuration (corresponds to a .toml sidecar file)
#[derive(Debug, Deserialize)]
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
    /// Toggle key: shift / ctrl+space / alt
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
    Alt,
}

/// Mode key configuration
#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct ModeConfig {
    /// Key that enters extended mode, e.g. "=". None means no extended mode.
    pub mode_key: Option<char>,
}

/// Selection key configuration
#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct SelectionConfig {
    /// Selection key list, index 0 = first selection key.
    /// Space is always index 0 when space_is_index0 is true.
    pub selkeys: Vec<char>,
    /// true  = space selects index 0, selkeys[0] selects index 1
    /// false = selkeys[0] selects index 0 (conventional IME behavior)
    pub space_is_index0: bool,
    /// End keys — pressing these commits index 0 immediately
    pub endkeys: Vec<char>,
}

/// Commit behavior configuration
#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct CommitConfig {
    /// Auto-commit when there is only one candidate and no longer prefix
    pub auto_commit_single: bool,
    /// Auto-commit when the maximum key length is reached
    pub auto_full_up: bool,
    /// Space key behavior in the ambiguous state
    pub space_in_ambiguous: SpaceAmbiguousAction,
}

#[derive(Debug, Deserialize, Default, PartialEq, Clone)]
#[serde(rename_all = "snake_case")]
pub enum SpaceAmbiguousAction {
    /// Space confirms the key sequence and shows the candidate window
    #[default]
    ShowCandidates,
    /// Space commits the first candidate directly (skips candidate window)
    CommitFirst,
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
            endkeys: vec![],
        }
    }
}

impl Default for CommitConfig {
    fn default() -> Self {
        Self {
            auto_commit_single: true,
            auto_full_up: true,
            space_in_ambiguous: SpaceAmbiguousAction::default(),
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

pub fn config_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
    PathBuf::from(home).join(".config").join("hukiime")
}

pub fn tables_dir() -> PathBuf {
    config_dir().join("tables")
}

/// Directory where icon PNG files should be installed.
pub fn icons_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        dirs.push(PathBuf::from(home).join(".config").join("hukiime").join("icons"));
    }
    dirs
}

pub fn load_engines() -> anyhow::Result<Option<EnginesConfig>> {
    let path = config_dir().join("engines.toml");
    if !path.exists() {
        return Ok(None);
    }
    let content = std::fs::read_to_string(&path)?;
    let config: EnginesConfig = toml::from_str(&content)?;
    Ok(Some(config))
}

pub fn save_engines(config: &EnginesConfig) -> anyhow::Result<()> {
    let dir = config_dir();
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
auto_full_up = true
space_in_ambiguous = "show_candidates"
"#;
        let config = parse(toml_str).unwrap();

        assert_eq!(config.mode.mode_key, Some('='));
        assert_eq!(config.selection.selkeys, vec!['\'', '[', ']', '-', '\\']);
        assert!(config.selection.space_is_index0);
        assert!(config.commit.auto_commit_single);
        assert!(config.commit.auto_full_up);
        assert_eq!(
            config.commit.space_in_ambiguous,
            SpaceAmbiguousAction::ShowCandidates
        );
    }

    #[test]
    fn test_default_config() {
        let config = parse("").unwrap();
        assert!(config.mode.mode_key.is_none());
        assert!(!config.selection.space_is_index0);
        assert!(config.commit.auto_commit_single);
    }
}
