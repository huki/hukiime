use crate::ClientMessage;
use sidecar::{SwitchingConfig, SwitchingStyle, ToggleKey};

/// The zh/en mode is now a single shared value on `ServerState` (not per
/// connection), so this module only *decides* whether a message switches it.
/// The caller owns the shared `chinese_mode` cell and applies the decision.
///
/// This covers the two switch triggers that used to come back from
/// `SwitchingManager::handle()` as `Switched`:
///   - `SetChineseMode` (any style — explicit request from app / tray / Ctrl+Space)
///   - the standalone toggle key (slope: Shift tap or Ctrl+Space)
///
/// Framework-style Activate/Deactivate mode changes are handled in the
/// Activate/Deactivate branches of `server.rs` (they additionally emit
/// `Reset` + `Config`, so they stay there).

/// Decide whether `msg` switches the zh/en mode, given the current mode.
/// Returns `Some(new_mode)` when a switch is requested, `None` otherwise.
pub fn detect_switch(msg: &ClientMessage, config: &SwitchingConfig, current: bool) -> Option<bool> {
    match msg {
        ClientMessage::SetChineseMode { chinese } => {
            // Only act on an actual change (B10): resending the same value is
            // a no-op — no buffer clear, no ModeChanged, so adapters can
            // safely re-assert the current mode.
            (current != *chinese).then_some(*chinese)
        }
        ClientMessage::KeyEvent { modifiers, key } => {
            if config.style != SwitchingStyle::Standalone {
                return None;
            }
            let toggle = match config.toggle_key {
                ToggleKey::Shift => {
                    modifiers.shift
                        && !modifiers.ctrl
                        && !modifiers.alt
                        && is_shift_only(*key)
                }
                ToggleKey::CtrlSpace => modifiers.ctrl && *key == ' ',
            };
            if toggle {
                eprintln!(
                    "switching: toggling zh/en from {}",
                    if current { "Chinese" } else { "English" }
                );
                Some(!current)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// A lone Shift tap (sentinel char) counts as the toggle key; a printable
/// character never does (Shift+letter/symbol = literal commit per the
/// gcin/xcin/PIME convention).
fn is_shift_only(key: char) -> bool {
    key.is_ascii_control()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(style: SwitchingStyle, toggle: ToggleKey) -> SwitchingConfig {
        let mut c = SwitchingConfig::default();
        c.style = style;
        c.toggle_key = toggle;
        c
    }

    /// B10: resending the same mode is a no-op — no Switch, so the server does
    /// not clear the buffer and does not emit ModeChanged.
    #[test]
    fn set_same_value_is_none() {
        let c = cfg(SwitchingStyle::Standalone, ToggleKey::Shift);
        assert_eq!(detect_switch(&ClientMessage::SetChineseMode { chinese: true }, &c, true), None);
        assert_eq!(detect_switch(&ClientMessage::SetChineseMode { chinese: false }, &c, false), None);
        assert_eq!(detect_switch(&ClientMessage::SetChineseMode { chinese: true }, &c, false), Some(true));
        assert_eq!(detect_switch(&ClientMessage::SetChineseMode { chinese: false }, &c, true), Some(false));
    }

    /// A solo Shift tap toggles the mode when toggle_key = shift.
    #[test]
    fn shift_sentinel_toggles_in_standalone() {
        let c = cfg(SwitchingStyle::Standalone, ToggleKey::Shift);
        assert_eq!(
            detect_switch(
                &ClientMessage::KeyEvent {
                    key: '\x00',
                    modifiers: crate::Modifiers { ctrl: false, shift: true, alt: false },
                },
                &c,
                false,
            ),
            Some(true)
        );
    }

    /// A printable character carrying the shift modifier (Shift+A) is a literal
    /// commit per the gcin/xcin/PIME convention — it must not toggle the mode.
    #[test]
    fn shift_printable_does_not_toggle() {
        let c = cfg(SwitchingStyle::Standalone, ToggleKey::Shift);
        assert_eq!(
            detect_switch(
                &ClientMessage::KeyEvent {
                    key: 'a',
                    modifiers: crate::Modifiers { ctrl: false, shift: true, alt: false },
                },
                &c,
                false,
            ),
            None
        );
    }

    /// Ctrl+Space toggles when toggle_key = ctrl+space.
    #[test]
    fn ctrl_space_toggles_in_standalone() {
        let c = cfg(SwitchingStyle::Standalone, ToggleKey::CtrlSpace);
        assert_eq!(
            detect_switch(
                &ClientMessage::KeyEvent {
                    key: ' ',
                    modifiers: crate::Modifiers { ctrl: true, shift: false, alt: false },
                },
                &c,
                false,
            ),
            Some(true)
        );
    }

    /// Non-toggle messages are never a switch.
    #[test]
    fn other_messages_never_switch() {
        let c = cfg(SwitchingStyle::Standalone, ToggleKey::Shift);
        assert_eq!(detect_switch(&ClientMessage::GetStatus, &c, false), None);
        assert_eq!(detect_switch(&ClientMessage::NextEngine, &c, false), None);
        assert_eq!(detect_switch(&ClientMessage::PageUp, &c, false), None);
    }
}
