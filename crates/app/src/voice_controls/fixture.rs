use std::sync::OnceLock;

use gpui::{AnyElement, ParentElement, Styled, div, prelude::*, px};

use super::{VoiceControlHandlers, VoiceControlProps, VoiceControlState};

#[cfg(debug_assertions)]
static CAPTURE_FIXTURE_STATE: OnceLock<Option<VoiceControlState>> = OnceLock::new();

fn state_for_setting(setting: Option<&str>) -> Option<VoiceControlState> {
    match setting {
        Some("ready") => Some(VoiceControlState::Ready),
        Some("recording") => Some(VoiceControlState::Recording),
        Some("transcribing") => Some(VoiceControlState::Transcribing),
        _ => None,
    }
}

pub(crate) fn capture_fixture_state() -> Option<VoiceControlState> {
    #[cfg(debug_assertions)]
    {
        *CAPTURE_FIXTURE_STATE
            .get_or_init(|| state_for_setting(std::env::var("HULL_VOICE_CAPTURE").ok().as_deref()))
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

pub(crate) fn capture_fixture_active() -> bool {
    capture_fixture_state().is_some()
}

pub(crate) fn capture_fixture_busy() -> bool {
    matches!(
        capture_fixture_state(),
        Some(VoiceControlState::Recording | VoiceControlState::Transcribing)
    )
}

#[cfg(test)]
pub(crate) fn run_keyboard_fixture_child(test_name: &str) {
    let output =
        std::process::Command::new(std::env::current_exe().expect("test executable is available"))
            .args(["--ignored", "--exact", test_name, "--nocapture"])
            .env("HULL_VOICE_CAPTURE", "ready")
            .output()
            .expect("voice fixture keyboard child starts");
    let test_passed = String::from_utf8_lossy(&output.stdout)
        .lines()
        .any(|line| line.starts_with(&format!("test {test_name} ")) && line.ends_with(" ... ok"));
    assert!(
        output.status.success() && test_passed,
        "voice fixture keyboard child did not pass {test_name}:\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

pub(super) fn render(
    props: &VoiceControlProps<'_>,
    state: VoiceControlState,
) -> Option<AnyElement> {
    let handlers = VoiceControlHandlers::default();
    let status = match state {
        VoiceControlState::Recording => Some("Recording".to_owned()),
        VoiceControlState::Transcribing => Some("Transcribing…".to_owned()),
        _ => None,
    };
    let fixture = VoiceControlProps {
        id_prefix: props.id_prefix,
        state,
        simulated_preview: true,
        status,
        disabled_reason: Some("Voice controls are disabled in the SIMULATED preview.".to_owned()),
        shortcut: props.shortcut.clone(),
        handlers: &handlers,
        record_enabled: false,
        focus_handles: props.focus_handles,
        action_focus: props.action_focus,
        stop_focus: props.stop_focus,
        theme: props.theme,
        window: props.window,
    };
    super::render_voice_controls_inner(&fixture)
}

pub(super) fn simulated_marker(theme: &crate::theme::Theme, id_prefix: &str) -> AnyElement {
    div()
        .id(format!("{id_prefix}.voice-simulated"))
        .role(gpui::Role::Status)
        .aria_label("SIMULATED voice capture preview")
        .flex_shrink_0()
        .px(px(crate::theme::spacing::XS))
        .py(px(crate::theme::spacing::XXS))
        .border_1()
        .border_color(theme.border)
        .rounded(px(crate::theme::CONTROL_RADIUS))
        .bg(theme.surface)
        .text_size(px(crate::theme::META_SIZE))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.text)
        .child("SIMULATED")
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simulated_capture_settings_remain_distinct_from_live_key_dispatch() {
        for (setting, expected) in [
            (Some("ready"), Some(VoiceControlState::Ready)),
            (Some("recording"), Some(VoiceControlState::Recording)),
            (Some("transcribing"), Some(VoiceControlState::Transcribing)),
            (Some("invalid"), None),
            (None, None),
        ] {
            assert_eq!(state_for_setting(setting), expected);
        }
    }
}
