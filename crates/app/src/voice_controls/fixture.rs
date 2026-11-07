#[cfg(any(debug_assertions, feature = "offscreen-capture"))]
use std::sync::OnceLock;

use gpui::{AnyElement, ParentElement, Styled, div, prelude::*, px};

use super::{
    VoiceControlHandlers, VoiceControlPreview, VoiceControlProps, VoiceControlState,
    VoiceStatusSource,
};

#[cfg(any(debug_assertions, feature = "offscreen-capture"))]
static CAPTURE_FIXTURE_STATE: OnceLock<Option<VoiceControlState>> = OnceLock::new();

#[cfg(any(test, debug_assertions, feature = "offscreen-capture"))]
fn state_for_setting(setting: Option<&str>) -> Option<VoiceControlState> {
    match setting {
        Some("ready") => Some(VoiceControlState::Ready),
        Some("recording") => Some(VoiceControlState::Recording),
        Some("transcribing") => Some(VoiceControlState::Transcribing),
        _ => None,
    }
}

fn simulated_status(state: VoiceControlState) -> Option<&'static str> {
    match state {
        VoiceControlState::Recording => Some("Recording"),
        VoiceControlState::Transcribing => Some("Transcribing…"),
        _ => None,
    }
}

#[cfg(any(debug_assertions, feature = "offscreen-capture"))]
fn capture_fixture_mode_enabled() -> bool {
    cfg!(test)
        || std::env::args_os().any(|argument| argument == std::ffi::OsStr::new("--capture-fixture"))
}

pub(crate) fn capture_fixture_state() -> Option<VoiceControlState> {
    #[cfg(any(debug_assertions, feature = "offscreen-capture"))]
    {
        *CAPTURE_FIXTURE_STATE.get_or_init(|| {
            if capture_fixture_mode_enabled() {
                state_for_setting(std::env::var("HULL_VOICE_CAPTURE").ok().as_deref())
            } else {
                None
            }
        })
    }
    #[cfg(not(any(debug_assertions, feature = "offscreen-capture")))]
    {
        None
    }
}

pub(crate) fn capture_fixture_active() -> bool {
    capture_fixture_state().is_some()
}

#[cfg(any(test, debug_assertions, feature = "offscreen-capture"))]
fn elapsed_seconds_for_setting(setting: Option<&str>) -> u64 {
    setting
        .and_then(|value| value.parse().ok())
        .filter(|seconds: &u64| *seconds <= 3_600)
        .unwrap_or(7)
}

pub(crate) fn capture_fixture_elapsed_seconds() -> u64 {
    #[cfg(any(debug_assertions, feature = "offscreen-capture"))]
    {
        elapsed_seconds_for_setting(
            std::env::var("HULL_VOICE_CAPTURE_ELAPSED_SECONDS")
                .ok()
                .as_deref(),
        )
    }
    #[cfg(not(any(debug_assertions, feature = "offscreen-capture")))]
    {
        7
    }
}

#[cfg(test)]
pub(crate) fn run_capture_fixture_child(test_name: &str, setting: &str) {
    let output =
        std::process::Command::new(std::env::current_exe().expect("test executable is available"))
            .args(["--ignored", "--exact", test_name, "--nocapture"])
            .env("HULL_VOICE_CAPTURE", setting)
            .output()
            .expect("simulated voice fixture child starts");
    let test_passed = String::from_utf8_lossy(&output.stdout)
        .lines()
        .any(|line| line.starts_with(&format!("test {test_name} ")) && line.ends_with(" ... ok"));
    assert!(
        output.status.success() && test_passed,
        "simulated voice fixture child did not pass {test_name}:\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

pub(super) fn render(
    props: &VoiceControlProps<'_>,
    state: VoiceControlState,
) -> Option<AnyElement> {
    let handlers = VoiceControlHandlers::default();
    let status = if props.status_source == VoiceStatusSource::External {
        None
    } else {
        simulated_status(state).map(str::to_owned)
    };
    let fixture = VoiceControlProps {
        id_prefix: props.id_prefix,
        state,
        preview: VoiceControlPreview::Simulated,
        status_source: props.status_source,
        recording_cancel_visibility: props.recording_cancel_visibility,
        status,
        new_work_recording_presentation: props.new_work_recording_presentation,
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

pub(crate) fn simulated_marker(theme: &crate::theme::Theme, id_prefix: &str) -> AnyElement {
    let id = format!("{id_prefix}.voice-simulated");
    let selector = id.clone();
    div()
        .id(id)
        .debug_selector(move || selector)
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

    #[test]
    fn simulated_capture_status_matches_recording_and_transcribing_states() {
        assert_eq!(simulated_status(VoiceControlState::Ready), None);
        assert_eq!(
            simulated_status(VoiceControlState::Recording),
            Some("Recording")
        );
        assert_eq!(
            simulated_status(VoiceControlState::Transcribing),
            Some("Transcribing…")
        );
    }

    #[test]
    fn capture_elapsed_setting_accepts_required_times_and_falls_back_safely() {
        assert_eq!(elapsed_seconds_for_setting(Some("7")), 7);
        assert_eq!(elapsed_seconds_for_setting(Some("65")), 65);
        assert_eq!(elapsed_seconds_for_setting(Some("invalid")), 7);
        assert_eq!(elapsed_seconds_for_setting(Some("3601")), 7);
    }
}
