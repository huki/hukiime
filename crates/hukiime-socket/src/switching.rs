use crate::ClientMessage;
use sidecar::{SwitchingConfig, SwitchingStyle, ToggleKey};

/// 管理中英文切換狀態
pub struct SwitchingManager {
    pub chinese_mode: bool,
    config: SwitchingConfig,
}

impl SwitchingManager {
    pub fn new(config: SwitchingConfig) -> Self {
        Self {
            chinese_mode: config.default_chinese,
            config,
        }
    }

    pub fn default_chinese_mode(&self) -> bool {
        self.config.default_chinese
    }

    /// 處理 ClientMessage，判斷是否需要切換中英文
    /// 回傳 (是否切換了, 是否應該繼續處理這個按鍵)
    pub fn handle(&mut self, msg: &ClientMessage) -> SwitchResult {
        match msg {
            ClientMessage::SetChineseMode(mode) => {
                // Framework 模式：外部框架通知切換
                if self.config.style == SwitchingStyle::Framework {
                    self.chinese_mode = *mode;
                    return SwitchResult::Switched;
                }
                SwitchResult::Passthrough
            }
            ClientMessage::KeyEvent { modifiers, key } => {
                // Standalone 模式：自己偵測切換鍵
                if self.config.style == SwitchingStyle::Standalone {
                    let is_toggle = match self.config.toggle_key {
                        ToggleKey::Shift => {
                            modifiers.shift
                                && !modifiers.ctrl
                                && !modifiers.alt
                                && Self::is_shift_only(*key)
                        }
                        ToggleKey::CtrlSpace => modifiers.ctrl && *key == ' ',
                        ToggleKey::Alt => modifiers.alt && !modifiers.ctrl && !modifiers.shift,
                    };

                    if is_toggle {
                        self.chinese_mode = !self.chinese_mode;
                        eprintln!(
                            "切換到{}模式",
                            if self.chinese_mode {
                                "中文"
                            } else {
                                "英文"
                            }
                        );
                        return SwitchResult::Switched;
                    }
                }
                SwitchResult::Passthrough
            }
            ClientMessage::Activate => {
                // Framework 模式下 activate 代表進入中文模式
                if self.config.style == SwitchingStyle::Framework {
                    self.chinese_mode = true;
                }
                SwitchResult::Passthrough
            }
            ClientMessage::Deactivate => {
                // Framework 模式下 deactivate 代表離開中文模式
                if self.config.style == SwitchingStyle::Framework {
                    self.chinese_mode = false;
                }
                SwitchResult::Passthrough
            }
        }
    }

    /// Shift 單獨按下（沒有其他字元）才算切換
    fn is_shift_only(key: char) -> bool {
        // Shift 單獨按下時 key 通常是特殊值
        // 實際 keycode 處理在 adapter 層，這裡用 sentinel
        key == '\x00'
    }
}

#[derive(Debug, PartialEq)]
pub enum SwitchResult {
    /// 切換了中英文模式，不要繼續處理這個按鍵
    Switched,
    /// 不是切換鍵，繼續正常處理
    Passthrough,
}
