use crate::theme::ActiveHullTheme as _;

use gpui::{AnyElement, ParentElement, Styled, div, prelude::*, px};

use super::{
    VoiceControlHandlers, VoiceControlPreview, VoiceControlProps, VoiceControlState,
    VoiceStatusSource,
};

#[cfg(test)]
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

pub(crate) fn capture_fixture_state(cx: &gpui::App) -> Option<VoiceControlState> {
    let _ = cx;
    #[cfg(feature = "offscreen-capture")]
    {
        if let Some(scenario) = cx.try_global::<crate::offscreen_capture::CaptureScenario>() {
            return scenario.voice;
        }
    }
    #[cfg(test)]
    {
        return state_for_setting(std::env::var("HULL_VOICE_CAPTURE").ok().as_deref());
    }
    #[cfg(not(test))]
    {
        None
    }
}

pub(crate) fn capture_fixture_elapsed_seconds(cx: &gpui::App) -> u64 {
    #[cfg(feature = "offscreen-capture")]
    {
        if let Some(scenario) = cx.try_global::<crate::offscreen_capture::CaptureScenario>() {
            return scenario.voice_elapsed_seconds;
        }
    }
    let _ = cx;
    7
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
        cx: props.cx,
        window: props.window,
    };
    super::render_voice_controls_inner(&fixture)
}

pub(crate) fn simulated_marker(id_prefix: &str, cx: &gpui::App) -> AnyElement {
    let theme = cx.hull_theme();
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
