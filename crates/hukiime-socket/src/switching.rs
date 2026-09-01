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

    /// Replace the underlying config (e.g. after a hot reload swapped the
    /// engine bank; live zh/en mode is preserved by the caller).
    pub fn set_config(&mut self, config: SwitchingConfig) {
        self.config = config;
    }

    /// Process a ClientMessage and determine whether a zh/en switch should occur.
    pub fn handle(&mut self, msg: &ClientMessage) -> SwitchResult {
        match msg {
            ClientMessage::SetChineseMode { chinese } => {
                // Only act on an actual change (framework / standalone / tray may all send this).
                // Resending the same value is a no-op: no buffer clear, no ModeChanged, so
                // adapters can safely re-assert the current mode (B10).
                if self.chinese_mode == *chinese {
                    return SwitchResult::Passthrough;
                }
                self.chinese_mode = *chinese;
                SwitchResult::Switched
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
            ClientMessage::PageUp
            | ClientMessage::PageDown
            | ClientMessage::GetStatus
            | ClientMessage::NextEngine
            | ClientMessage::GetEngines => SwitchResult::Passthrough,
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
        // Adapters send '\x00' as sentinel for a lone Shift tap, but a printable
        // character is never a toggle even if it arrives with the shift modifier
        // (Shift+letter/symbol = literal commit per gcin/xcin/PIME convention).
        key.is_ascii_control()
    }
}

#[derive(Debug, PartialEq)]
pub enum SwitchResult {
    /// Mode was toggled; do not process this key further
    Switched,
    /// Not a toggle key; continue normal processing
    Passthrough,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manager(default_chinese: bool) -> SwitchingManager {
        let mut config = SwitchingConfig::default();
        config.default_chinese = default_chinese;
        SwitchingManager::new(config)
    }

    /// B10: resending the same mode is a no-op — no Switch, so the server does
    /// not clear the buffer and does not emit ModeChanged.
    #[test]
    fn set_same_value_is_passthrough() {
        let mut m = manager(true);
        assert!(m.chinese_mode);
        assert_eq!(
            m.handle(&ClientMessage::SetChineseMode { chinese: true }),
            SwitchResult::Passthrough
        );
        assert!(m.chinese_mode, "chinese_mode must be preserved");
    }

    #[test]
    fn set_opposite_value_switches() {
        let mut m = manager(true);
        assert_eq!(
            m.handle(&ClientMessage::SetChineseMode { chinese: false }),
            SwitchResult::Switched
        );
        assert!(!m.chinese_mode);
    }

    /// A solo Shift tap ('\x00' sentinel) toggles the mode when toggle_key = shift.
    #[test]
    fn shift_sentinel_toggles_in_standalone() {
        let mut m = manager(false);
        assert_eq!(
            m.handle(&ClientMessage::KeyEvent {
                key: '\x00',
                modifiers: crate::Modifiers { ctrl: false, shift: true, alt: false },
            }),
            SwitchResult::Switched
        );
        assert!(m.chinese_mode);
    }

    /// A printable character carrying the shift modifier (Shift+A) is a literal
    /// commit per the gcin/xcin/PIME convention — it must not toggle the mode.
    #[test]
    fn shift_printable_does_not_toggle() {
        let mut m = manager(false);
        assert!(!m.chinese_mode, "start in English");
        assert_eq!(
            m.handle(&ClientMessage::KeyEvent {
                key: 'a',
                modifiers: crate::Modifiers { ctrl: false, shift: true, alt: false },
            }),
            SwitchResult::Passthrough
        );
        assert!(!m.chinese_mode, "Shift+a must not toggle");
    }
}
