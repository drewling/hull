//! The global shortcut that opens Quick Entry from any app. The chord lives in the keymap like every
//! shortcut; whether it is on lives in the preferences. `sync` makes macOS match both.

use gpui::{App, Keystroke};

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
/// the keymap or the setting changes.
pub(crate) fn sync(cx: &mut App) {
    let enabled = cx
        .try_global::<VoicePreferences>()
        .is_none_or(|preferences| preferences.quick_entry_shortcut);
    let chord = cx
        .try_global::<KeymapState>()
        .and_then(|keymap| keymap.chord(ActionId::QuickEntry))
        .filter(|_| enabled)
        .map(str::to_owned);
    let error = match chord {
        Some(chord) => register(&chord).err(),
        None => {
            service::clear_hotkey();
            None
        }
    };
    cx.set_global(HotkeyStatus { error });
}

/// Releases the shortcut while the user records a new one, so the recorder sees the keys.
pub(crate) fn suspend(cx: &mut App) {
    service::clear_hotkey();
    cx.set_global(HotkeyStatus::default());
}

fn register(chord: &str) -> Result<(), String> {
    let shown = keymap::format_chord(chord).unwrap_or_else(|| chord.to_owned());
    let (key_code, modifiers) = carbon_hotkey(chord).ok_or_else(|| {
        format!("{shown} can’t be used as a global shortcut. Record a different one.")
    })?;
    service::register_hotkey(key_code, modifiers).map_err(|status| {
        tracing::warn!(status, "macOS refused the Quick Entry shortcut");
        format!("macOS couldn’t register {shown}. Another app may be using it. Record a different shortcut.")
    })
}

const COMMAND: u32 = 0x100;
const SHIFT: u32 = 0x200;
const OPTION: u32 = 0x800;
const CONTROL: u32 = 0x1000;

/// The Carbon key code and modifier flags for a saved chord, if it is one macOS can hold.
fn carbon_hotkey(chord: &str) -> Option<(u32, u32)> {
    let stroke: Keystroke = keymap::parse_chord(chord).ok()?;
    let held = stroke.modifiers;
    // Without ⌘, ⌃ or ⌥ the key would stop typing in every app.
    if !(held.platform || held.control || held.alt) {
        return None;
    }
    let modifiers = [
        (held.platform, COMMAND),
        (held.shift, SHIFT),
        (held.alt, OPTION),
        (held.control, CONTROL),
    ]
    .into_iter()
    .filter_map(|(on, flag)| on.then_some(flag))
    .sum();
    Some((key_code(&stroke.key)?, modifiers))
}

/// US keyboard virtual key codes (`Carbon/HIToolbox/Events.h`), which follow the physical key.
fn key_code(key: &str) -> Option<u32> {
    Some(match key {
        "a" => 0,
        "s" => 1,
        "d" => 2,
        "f" => 3,
        "h" => 4,
        "g" => 5,
        "z" => 6,
        "x" => 7,
        "c" => 8,
        "v" => 9,
        "b" => 11,
        "q" => 12,
        "w" => 13,
        "e" => 14,
        "r" => 15,
        "y" => 16,
        "t" => 17,
        "1" => 18,
        "2" => 19,
        "3" => 20,
        "4" => 21,
        "6" => 22,
        "5" => 23,
        "=" => 24,
        "9" => 25,
        "7" => 26,
        "-" => 27,
        "8" => 28,
        "0" => 29,
        "]" => 30,
        "o" => 31,
        "u" => 32,
        "[" => 33,
        "i" => 34,
        "p" => 35,
        "enter" => 36,
        "l" => 37,
        "j" => 38,
        "'" => 39,
        "k" => 40,
        ";" => 41,
        "\\" => 42,
        "," => 43,
        "/" => 44,
        "n" => 45,
        "m" => 46,
        "." => 47,
        "tab" => 48,
        "space" => 49,
        "`" => 50,
        "f1" => 122,
        "f2" => 120,
        "f3" => 99,
        "f4" => 118,
        "f5" => 96,
        "f6" => 97,
        "f7" => 98,
        "f8" => 100,
        "f9" => 101,
        "f10" => 109,
        "f11" => 103,
        "f12" => 111,
        "left" => 123,
        "right" => 124,
        "down" => 125,
        "up" => 126,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_hyper_chord_maps_to_h_with_all_four_modifiers() {
        let default = keymap::chord(ActionId::QuickEntry).unwrap();
        assert_eq!(
            carbon_hotkey(default),
            Some((4, COMMAND | SHIFT | OPTION | CONTROL))
        );
    }

    #[test]
    fn a_key_the_system_cannot_hold_is_refused() {
        assert_eq!(carbon_hotkey("secondary-pageup"), None);
    }

    #[test]
    fn a_key_that_types_a_character_is_refused_without_a_command_control_or_option() {
        assert_eq!(carbon_hotkey("space"), None);
        assert_eq!(carbon_hotkey("shift-h"), None);
        assert!(carbon_hotkey("alt-h").is_some());
    }
}
