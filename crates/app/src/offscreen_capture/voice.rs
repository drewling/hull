use crate::theme::ActiveHullTheme as _;

use gpui::{AnyElement, ParentElement, Styled, div, prelude::*, px};

use crate::voice_controls::{
    VoiceControlHandlers, VoiceControlPreview, VoiceControlProps, VoiceControlState,
    VoiceStatusSource,
};

fn simulated_status(state: VoiceControlState) -> Option<&'static str> {
    match state {
        VoiceControlState::Recording => Some("Recording"),
        VoiceControlState::Transcribing => Some("Transcribing…"),
        _ => None,
    }
}

pub(crate) fn render(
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
    crate::voice_controls::render_voice_controls_inner(&fixture)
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
