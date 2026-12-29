//! The global shortcut that opens Quick Entry from any app. The chord lives in the keymap like every
//! shortcut; whether it is on lives in the preferences. `sync` makes macOS match both.

use gpui::{App, Keystroke, Modifiers};

use super::service;
use crate::{
    keymap::{self, ActionId, KeymapState},
    voice_preferences::VoicePreferences,
};

/// Why macOS is not holding the shortcut, for the Shortcuts row.
#[derive(Default)]
pub(crate) struct HotkeyStatus {
    pub error: Option<String>,
}

impl gpui::Global for HotkeyStatus {}

/// Registers the saved shortcut when it is on and has a key, and releases it otherwise. Call after
/// the keymap or the setting changes. Says whether macOS now holds the shortcut.
pub(crate) fn sync(cx: &mut App) -> bool {
    let enabled = cx
        .try_global::<VoicePreferences>()
        .is_none_or(|preferences| preferences.quick_entry_shortcut);
    let chord = cx
        .try_global::<KeymapState>()
        .and_then(|keymap| keymap.chord(ActionId::QuickEntry))
        .filter(|_| enabled)
        .map(str::to_owned);
    let error = match &chord {
        Some(chord) => register(chord).err(),
        None => {
            service::clear_hotkey();
            None
        }
    };
    let held = chord.is_some() && error.is_none();
    cx.set_global(HotkeyStatus { error });
    held
}

/// Releases the shortcut while the user records a new one, so the recorder sees the keys.
pub(crate) fn suspend(cx: &mut App) {
    service::clear_hotkey();
    cx.set_global(HotkeyStatus::default());
}

/// Registers `chord` in place of the current shortcut, or says why macOS will not.
pub(crate) fn register(chord: &str) -> Result<(), String> {
    let shown = keymap::format_chord(chord).unwrap_or_else(|| chord.to_owned());
    let (key_code, modifiers) = carbon_hotkey(chord).ok_or_else(|| {
        format!("{shown} can’t be used as a global shortcut. Record a different one.")
    })?;
    service::register_hotkey(key_code, modifiers).map_err(|status| {
        let system = if cfg!(windows) { "Windows" } else { "macOS" };
        tracing::warn!(status, %system, "Quick Entry shortcut registration failed");
        format!("{system} couldn’t register {shown}. Another app may be using it. Record a different shortcut.")
    })
}

pub(super) const COMMAND: u32 = 0x100;
pub(super) const SHIFT: u32 = 0x200;
pub(super) const OPTION: u32 = 0x800;
pub(super) const CONTROL: u32 = 0x1000;

/// The Carbon key code and modifier flags for a saved chord, if it is one macOS can hold.
fn carbon_hotkey(chord: &str) -> Option<(u32, u32)> {
    let stroke: Keystroke = keymap::parse_chord(chord).ok()?;
    let modifiers = carbon_modifiers(stroke.modifiers)?;
    Some((
        service::key_code(&stroke.key, stroke.modifiers.platform)?,
        modifiers,
    ))
}

/// The Carbon flags for the held modifiers, if they make a global shortcut.
fn carbon_modifiers(held: Modifiers) -> Option<u32> {
    // Without ⌘, ⌃ or ⌥ the key would stop typing in every app.
    if !(held.platform || held.control || held.alt) {
        return None;
    }
    let flags = [
        (held.platform, COMMAND),
        (held.shift, SHIFT),
        (held.alt, OPTION),
        (held.control, CONTROL),
    ]
    .into_iter()
    .filter_map(|(on, flag)| on.then_some(flag))
    .sum();
    Some(flags)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Looking up a typed character makes macOS register the test process as an app (#7867), so
    // these use named keys or check the modifiers alone.
    #[test]
    fn the_default_hyper_chord_registers_with_all_four_modifiers() {
        let default = keymap::chord(ActionId::QuickEntry).unwrap();
        let modifiers = carbon_modifiers(keymap::parse_chord(default).unwrap().modifiers);
        assert_eq!(modifiers, Some(COMMAND | SHIFT | OPTION | CONTROL));
    }

    #[test]
    fn a_key_the_system_cannot_hold_is_refused() {
        #[cfg(target_os = "macos")]
        assert_eq!(carbon_hotkey("secondary-pageup"), None);
        #[cfg(windows)]
        assert!(carbon_hotkey("secondary-pageup").is_some());
    }

    #[test]
    fn a_key_that_types_a_character_is_refused_without_a_command_control_or_option() {
        assert_eq!(carbon_hotkey("space"), None);
        assert_eq!(carbon_hotkey("shift-h"), None);
        assert!(carbon_hotkey("alt-f5").is_some());
    }
}
