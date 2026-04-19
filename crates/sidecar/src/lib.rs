use serde::Deserialize;

/// 輸入法行為設定（對應 .toml sidecar 檔案）
#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct SidecarConfig {
    pub mode: ModeConfig,
    pub selection: SelectionConfig,
    pub commit: CommitConfig,
    pub switching: SwitchingConfig,  // 新增
}

#[derive(Debug, Deserialize, Clone)]  // 加 Clone
#[serde(default)]

pub struct SwitchingConfig {
    /// standalone = 輸入法自己管中英切換
    /// framework  = 由外部框架管切換
    pub style: SwitchingStyle,
    /// 切換鍵：shift / ctrl+space / alt
    pub toggle_key: ToggleKey,
    /// 預設是否中文模式
    pub default_chinese: bool,
}

#[derive(Debug, Deserialize, Default, PartialEq, Clone)]
#[serde(rename_all = "snake_case")]
pub enum SwitchingStyle {
    #[default]
    Standalone,   // 預設，輸入法自己管
    Framework,    // 由外部框架管
}

#[derive(Debug, Deserialize, PartialEq, Clone)]
#[serde(rename_all = "snake_case")]
pub enum ToggleKey {
    Shift,
    CtrlSpace,
    Alt,
}

/// 模式鍵設定
#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct ModeConfig {
    /// 進入擴充模式的按鍵，例如 "=" 
    /// None 表示這個輸入法沒有擴充模式
    pub mode_key: Option<char>,
}

/// 選字鍵設定
#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct SelectionConfig {
    /// 選字鍵列表，index 0 = 第一個選字鍵
    /// 空白鍵永遠是 index 0（由 space_is_index0 控制）
    pub selkeys: Vec<char>,
    /// true = 空白鍵選 index 0，selkeys[0] 選 index 1
    /// false = selkeys[0] 選 index 0（一般輸入法的做法）
    pub space_is_index0: bool,
}

/// 送字行為設定
#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct CommitConfig {
    /// true = 唯一候選且無更長前綴時，直接送字不開候選窗
    pub auto_commit_single: bool,
    /// true = 打滿 maxkey 碼自動送字
    pub auto_full_up: bool,
    /// 歧義狀態下空白鍵的行為
    pub space_in_ambiguous: SpaceAmbiguousAction,
}

#[derive(Debug, Deserialize, Default, PartialEq, Clone)]
#[serde(rename_all = "snake_case")]
pub enum SpaceAmbiguousAction {
    /// 空白鍵 = 確認碼序結束，顯示候選窗
    #[default]
    ShowCandidates,
    /// 空白鍵 = 直接送出第一候選（跳過候選窗）
    CommitFirst,
}

/// 各欄位的預設值
impl Default for SidecarConfig {
    fn default() -> Self {
        Self {
            mode: ModeConfig::default(),
            selection: SelectionConfig::default(),
            commit: CommitConfig::default(),
            switching: SwitchingConfig::default(),  // 新增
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


/// 從 TOML 字串解析 SidecarConfig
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
        // 空的 toml，全部用預設值
        let config = parse("").unwrap();
        assert!(config.mode.mode_key.is_none());
        assert!(!config.selection.space_is_index0);
        assert!(config.commit.auto_commit_single);
    }
}