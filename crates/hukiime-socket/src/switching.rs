use crate::ClientMessage;
use sidecar::{SwitchingConfig, SwitchingStyle, ToggleKey};

/// Manages zh/en switching state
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

    /// Process a ClientMessage and determine whether a zh/en switch should occur.
    pub fn handle(&mut self, msg: &ClientMessage) -> SwitchResult {
        match msg {
            ClientMessage::SetChineseMode(mode) => {
                // Framework mode: an external framework signals the switch
                if self.config.style == SwitchingStyle::Framework {
                    self.chinese_mode = *mode;
                    return SwitchResult::Switched;
                }
                SwitchResult::Passthrough
            }
            ClientMessage::KeyEvent { modifiers, key } => {
                // Standalone mode: detect the toggle key ourselves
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
                            "switched to {} mode",
                            if self.chinese_mode { "Chinese" } else { "English" }
                        );
                        return SwitchResult::Switched;
                    }
                }
                SwitchResult::Passthrough
            }
            ClientMessage::Activate => {
                // Framework mode: Activate means entering Chinese mode
                if self.config.style == SwitchingStyle::Framework {
                    self.chinese_mode = true;
                }
                SwitchResult::Passthrough
            }
            ClientMessage::PageUp | ClientMessage::PageDown | ClientMessage::GetStatus => {
                SwitchResult::Passthrough
            }
            ClientMessage::Deactivate => {
                // Framework mode: Deactivate means leaving Chinese mode
                if self.config.style == SwitchingStyle::Framework {
                    self.chinese_mode = false;
                }
                SwitchResult::Passthrough
            }
        }
    }

    /// A lone Shift tap (no other character) counts as the toggle key.
    fn is_shift_only(key: char) -> bool {
        // The adapter sends '\x00' as sentinel for a lone Shift tap
        key == '\x00'
    }
}

#[derive(Debug, PartialEq)]
pub enum SwitchResult {
    /// Mode was toggled; do not process this key further
    Switched,
    /// Not a toggle key; continue normal processing
    Passthrough,
}
