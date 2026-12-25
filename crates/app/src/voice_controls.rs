use crate::theme::ActiveHullTheme as _;
use std::{
    cell::Cell,
    ops::Range,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, ClickEvent, Entity, FocusHandle, KeyDownEvent, Pixels, SharedString, Styled,
    Window, div, prelude::*, px,
};
use gpui_component::{
    Colorize as _, Disableable as _, Icon, IconName,
    button::{ButtonCustomVariant, ButtonVariant, ButtonVariants},
    input::TextareaState,
    tooltip::Tooltip,
};

use crate::hull_spinner::HULL_SPINNER_INLINE_SIZE;
use crate::{
    composer_pill::{ComposerPillFocusHandles, Listener},
    theme::{CONTROL_HEIGHT, META_SIZE, spacing},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum DictateKeyPhase {
    #[default]
    Idle,
    Pending,
    Holding,
}

pub(crate) const HOLD_TO_TALK_THRESHOLD: std::time::Duration =
    std::time::Duration::from_millis(250);
pub(crate) const MODEL_MISSING_MESSAGE: &str =
    "To record, download the voice model in Settings > General.";
pub(crate) const MODEL_MISSING_TOOLTIP: &str = MODEL_MISSING_MESSAGE;
pub(crate) const fn voice_record_enabled(model_missing: bool) -> bool {
    !model_missing
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum VoiceControlState {
    #[default]
    Hidden,
    Ready,
    Starting,
    Recording,
    Transcribing,
    Draft,
    DraftEdited,
}

impl VoiceControlState {
    pub(crate) const fn is_busy(self) -> bool {
        matches!(self, Self::Starting | Self::Recording | Self::Transcribing)
    }
}

#[derive(Clone, Default)]
pub(crate) struct VoiceControlHandlers {
    pub record: Option<Listener>,
    pub stop: Option<Listener>,
    pub cancel: Option<Listener>,
    pub discard: Option<Listener>,
    pub hold_press: Option<Listener>,
    pub hold_release: Option<Listener>,
}

pub(crate) struct VoiceControlProps<'a> {
    pub id_prefix: &'a str,
    pub state: VoiceControlState,
    pub status: Option<String>,
    pub disabled_reason: Option<String>,
    pub shortcut: Option<String>,
    pub handlers: &'a VoiceControlHandlers,
    pub record_enabled: bool,
    pub model_missing: bool,
    pub interactions_disabled: bool,
    pub focus_handles: Option<&'a ComposerPillFocusHandles>,
    pub action_focus: Option<&'a FocusHandle>,
    pub cx: &'a gpui::App,
    pub window: Option<&'a Window>,
}

enum ButtonContent {
    Icon(IconName),
    Element(AnyElement),
}

struct ButtonSpec {
    suffix: &'static str,
    label: &'static str,
    content: ButtonContent,
    handler: Option<Listener>,
    focus: Option<FocusHandle>,
    tooltip: String,
    show_shortcut: bool,
    variant: ButtonVariant,
    pointer_started: Option<Rc<Cell<Option<Instant>>>>,
    hold_click_pending: Option<Rc<Cell<bool>>>,
    hold_press: Option<Listener>,
}

fn focusable(
    button: AnyElement,
    focus: Option<(&FocusHandle, bool)>,
    handler: Option<Listener>,
    window: Option<&Window>,
    cx: &gpui::App,
) -> AnyElement {
    if let (Some((focus, circular)), Some(handler), Some(window)) = (focus, handler, window) {
        let ring = if circular {
            crate::theme::round_focus_ring(
                button,
                focus,
                window,
                cx,
                (CONTROL_HEIGHT, CONTROL_HEIGHT),
            )
        } else {
            crate::theme::focus_ring(button, focus, window, cx)
        };
        div()
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if crate::components::is_plain_activation(event) {
                    handler(&ClickEvent::default(), window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            })
            .child(ring)
            .into_any_element()
    } else {
        button
    }
}

fn should_dispatch_record_click(
    event: &ClickEvent,
    held_for: Option<Duration>,
    hold_click_pending: &Cell<bool>,
) -> bool {
    if !matches!(event, ClickEvent::Mouse(_)) {
        return true;
    }

    let released_after_hold = hold_click_pending.replace(false);
    !released_after_hold && held_for.is_none_or(|duration| duration < HOLD_TO_TALK_THRESHOLD)
}

fn start_pointer_record_hold(
    pointer_started: &Cell<Option<Instant>>,
    hold_click_pending: &Cell<bool>,
) {
    pointer_started.set(Some(Instant::now()));
    hold_click_pending.set(false);
}

fn finish_pointer_record_hold(
    pointer_started: &Cell<Option<Instant>>,
    hold_click_pending: &Cell<bool>,
    ended_outside: bool,
) {
    let held_for = pointer_started.take().map(|started| started.elapsed());
    hold_click_pending
        .set(!ended_outside && held_for.is_some_and(|duration| duration >= HOLD_TO_TALK_THRESHOLD));
}

fn record_tooltip(reason: &str, shortcut: Option<&str>, enabled: bool) -> String {
    if enabled {
        shortcut.map_or_else(|| reason.to_owned(), |chord| format!("{reason} · {chord}"))
    } else {
        reason.to_owned()
    }
}

fn voice_button_tooltip(
    props: &VoiceControlProps<'_>,
    tooltip: String,
    show_shortcut: bool,
) -> String {
    if show_shortcut {
        record_tooltip(&tooltip, props.shortcut.as_deref(), props.record_enabled)
    } else {
        tooltip
    }
}

fn render_button(props: &VoiceControlProps<'_>, spec: ButtonSpec) -> Option<AnyElement> {
    let handler = spec.handler.clone();
    handler.as_ref()?;
    let id = format!("{}.{}", props.id_prefix, spec.suffix);
    let tooltip = voice_button_tooltip(props, spec.tooltip, spec.show_shortcut);
    // With no model the record button stays live: its handler opens Settings > General instead.
    let active_handler = handler;
    let key_handler = (!props.interactions_disabled)
        .then(|| active_handler.clone())
        .flatten();
    let selector = id.clone();
    let accessibility_label = match (&props.disabled_reason, spec.suffix) {
        (Some(reason), "voice-record") => format!("{} unavailable: {reason}", spec.label),
        _ => spec.label.to_owned(),
    };
    let mut control = crate::components::action_button(
        id.clone(),
        if spec.suffix == "voice-record" {
            crate::components::ActionVariant::Selector
        } else {
            crate::components::ActionVariant::Default
        },
        crate::components::ActionSize::Icon,
    )
    .debug_selector(move || selector)
    .accessibility_id(id.clone())
    .accessibility_label(accessibility_label)
    .map(|button| match spec.content {
        ButtonContent::Icon(icon) => button.icon(Icon::new(icon)),
        ButtonContent::Element(child) => button.child(child).p_0(),
    })
    .border_1()
    .disabled(props.interactions_disabled)
    .tab_stop(spec.focus.is_none())
    .when_some(active_handler, |button, handler| {
        button.on_click(move |event, window, cx| handler(event, window, cx))
    });
    if spec.suffix == "voice-record"
        && props.record_enabled
        && let Some(pointer_started) = spec.pointer_started.clone()
    {
        let hold_press = spec.hold_press.clone();
        let hold_click_pending = spec.hold_click_pending.clone();
        control = control.on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
            if let Some(pending) = &hold_click_pending {
                start_pointer_record_hold(pointer_started.as_ref(), pending.as_ref());
            } else {
                pointer_started.set(Some(Instant::now()));
            }
            if let Some(handler) = &hold_press {
                handler(&ClickEvent::default(), window, cx);
            }
        });
    }
    control = control.with_variant(spec.variant).when(
        spec.suffix == "voice-stop" && !props.interactions_disabled,
        |button| {
            // The custom variant's resting fill is blended with transparency.
            button.bg(props.cx.hull_theme().status_error).border_0()
        },
    );
    if let Some(focus) = spec.focus.as_ref() {
        control = control.track_focus(focus);
    }
    let control = control.tooltip(tooltip);
    let control = if spec.suffix == "voice-record" && props.model_missing {
        div()
            .relative()
            .child(control)
            .child(
                div()
                    .absolute()
                    .top(px(spacing::XXS))
                    .right(px(spacing::XXS))
                    .size(px(spacing::XXS))
                    .rounded_full()
                    .bg(props.cx.hull_theme().status_error),
            )
            .into_any_element()
    } else {
        control.into_any_element()
    };
    Some(focusable(
        control,
        spec.focus
            .as_ref()
            .map(|focus| (focus, matches!(spec.suffix, "voice-record" | "voice-stop"))),
        key_handler,
        props.window,
        props.cx,
    ))
}

fn status_element(status: String, id_prefix: &str, announce: bool, cx: &gpui::App) -> AnyElement {
    let theme = cx.hull_theme();
    let id = if announce {
        format!("{id_prefix}.voice-status")
    } else {
        format!("{id_prefix}.voice-recording-clock")
    };
    let selector = id.clone();
    let element = div()
        .id(id)
        .debug_selector(move || selector)
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .min_w_0()
        .flex_1()
        .truncate();
    if announce {
        let full_status = status.clone();
        let element =
            element.tooltip(move |window, cx| Tooltip::new(full_status.clone()).build(window, cx));
        element
            .role(gpui::Role::Status)
            .child(status)
            .into_any_element()
    } else {
        element.child(status).into_any_element()
    }
}

fn render_discard(props: &VoiceControlProps<'_>) -> Option<AnyElement> {
    let handler = props.handlers.discard.clone();
    handler.as_ref()?;
    let label = if props.state == VoiceControlState::DraftEdited {
        "Keep edits"
    } else {
        "Discard draft"
    };
    let id = format!("{}.voice-discard", props.id_prefix);
    let control = crate::components::action_button(
        id.clone(),
        crate::components::ActionVariant::Default,
        crate::components::ActionSize::Small,
    )
    .accessibility_id(id)
    .accessibility_label(label)
    .label(label)
    .tab_stop(false)
    .when_some(handler.clone(), |button, handler| {
        button.on_click(move |event, window, cx| handler(event, window, cx))
    })
    .into_any_element();
    Some(focusable(
        control,
        props
            .focus_handles
            .map(|handles| (&handles.voice_discard, false)),
        handler,
        props.window,
        props.cx,
    ))
}

/// The editor's own right margin, which its text wraps before.
const EDITOR_WRAP_MARGIN: f32 = 10.0;

/// The editor `field`, with the words heard so far drawn where they will land: the draft and the
/// words, muted and italic so they read as provisional, fill the editor's own text box, so nothing
/// moves. The editor stays underneath, unseen, to keep focus and keys.
pub(crate) fn editor_with_draft_words(
    editor: &Entity<TextareaState>,
    field: impl IntoElement,
    preview: Option<(SharedString, Range<usize>)>,
    text_size: f32,
) -> gpui::Div {
    let editor = editor.clone();
    div()
        .relative()
        .w_full()
        .child(
            div()
                .w_full()
                .when(preview.is_some(), |field| field.opacity(0.))
                .child(field),
        )
        .children(preview.map(|(text, words)| {
            div()
                .debug_selector(|| "dictation-draft".to_owned())
                .absolute()
                .inset_0()
                .child(
                    gpui::canvas(
                        |_, _, _| (),
                        move |_, (), window, cx| {
                            paint_draft_words(&editor, &text, &words, px(text_size), window, cx);
                        },
                    )
                    .size_full(),
                )
        }))
}

/// Paints `text` over the editor's last laid-out text box, keeping the editor's scroll unless the
/// end of the new words would fall outside it.
fn paint_draft_words(
    editor: &Entity<TextareaState>,
    text: &SharedString,
    words: &Range<usize>,
    text_size: Pixels,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    let state = editor.read(cx);
    let (Some(bounds), Some(line_height)) = (state.text_bounds(), state.line_height()) else {
        return;
    };
    let scrolled = -state.scroll_offset().y;
    let theme = cx.hull_theme();
    let font = window.text_style().font();
    let run = |len, color: gpui::Rgba, font: gpui::Font| gpui::TextRun {
        len,
        font,
        color: color.into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let runs = [
        run(words.start, theme.text, font.clone()),
        run(words.len(), theme.text_muted, font.clone().italic()),
        run(text.len() - words.end, theme.text, font),
    ];
    let wrap = bounds.size.width - px(EDITOR_WRAP_MARGIN);
    // A shaping failure only costs this frame of the preview.
    let Ok(lines) =
        window
            .text_system()
            .shape_text(text.clone(), text_size, &runs, Some(wrap), None)
    else {
        return;
    };
    let (mut start, mut top, mut words_end) = (0, px(0.), px(0.));
    for line in &lines {
        if (start..=start + line.len()).contains(&words.end)
            && let Some(at) = line.position_for_index(words.end - start, line_height)
        {
            words_end = top + at.y;
        }
        start += line.len() + 1;
        top += line.size(line_height).height;
    }
    let scroll = scrolled
        .max(words_end + line_height - bounds.size.height)
        .min(words_end);
    window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
        let mut origin = bounds.origin - gpui::point(px(0.), scroll);
        for line in &lines {
            // As above: a paint failure leaves a gap for one frame.
            line.paint(
                origin,
                line_height,
                gpui::TextAlign::Left,
                Some(bounds),
                window,
                cx,
            )
            .ok();
            origin.y += line.size(line_height).height;
        }
    });
}

pub(crate) fn render_voice_controls(props: &VoiceControlProps<'_>) -> Option<AnyElement> {
    if props.state == VoiceControlState::Hidden {
        return None;
    }
    let pointer_started = Rc::new(Cell::new(None::<Instant>));
    let hold_click_pending = Rc::new(Cell::new(false));
    let status = props.status.clone();
    let mut children: Vec<AnyElement> = match props.state {
        VoiceControlState::Hidden => return None,
        VoiceControlState::Ready => {
            render_ready_control(props, pointer_started.clone(), hold_click_pending.clone())
                .into_iter()
                .collect()
        }
        VoiceControlState::Starting | VoiceControlState::Transcribing => {
            render_cancel_control(props).into_iter().collect()
        }
        VoiceControlState::Recording => render_stop_control(props).into_iter().collect(),
        VoiceControlState::Draft | VoiceControlState::DraftEdited => {
            render_discard(props).into_iter().collect()
        }
    };
    if let Some(status) = status.filter(|text| !text.is_empty()) {
        children.push(status_element(
            status,
            props.id_prefix,
            props.state != VoiceControlState::Recording,
            props.cx,
        ));
    }
    let controls = div()
        .id(format!("{}.voice-controls", props.id_prefix))
        .flex()
        .items_center()
        .min_w_0()
        .flex_1()
        .gap(px(spacing::XS))
        .children(children)
        .on_mouse_up(gpui::MouseButton::Left, {
            let handler = props.handlers.hold_release.clone();
            let pointer_started = pointer_started.clone();
            let hold_click_pending = hold_click_pending.clone();
            move |_, window, cx| {
                finish_pointer_record_hold(
                    pointer_started.as_ref(),
                    hold_click_pending.as_ref(),
                    false,
                );
                if let Some(handler) = &handler {
                    handler(&ClickEvent::default(), window, cx);
                }
            }
        })
        .on_mouse_up_out(gpui::MouseButton::Left, {
            let handler = props.handlers.hold_release.clone();
            let pointer_started = pointer_started.clone();
            let hold_click_pending = hold_click_pending.clone();
            move |_, window, cx| {
                finish_pointer_record_hold(
                    pointer_started.as_ref(),
                    hold_click_pending.as_ref(),
                    true,
                );
                if let Some(handler) = &handler {
                    handler(&ClickEvent::default(), window, cx);
                }
            }
        });
    Some(controls.into_any_element())
}

fn render_ready_control(
    props: &VoiceControlProps<'_>,
    pointer_started: Rc<Cell<Option<Instant>>>,
    hold_click_pending: Rc<Cell<bool>>,
) -> Option<AnyElement> {
    let hold_press = props.handlers.hold_press.clone();
    let handler =
        if let (Some(handler), Some(_)) = (props.handlers.record.clone(), hold_press.as_ref()) {
            let pointer_started = pointer_started.clone();
            let hold_click_pending_for_click = hold_click_pending.clone();
            Some(Rc::new(
                move |event: &ClickEvent, window: &mut Window, cx: &mut gpui::App| {
                    let held_for = pointer_started.get().map(|started| started.elapsed());
                    if !should_dispatch_record_click(
                        event,
                        held_for,
                        hold_click_pending_for_click.as_ref(),
                    ) {
                        return;
                    }
                    handler(event, window, cx);
                },
            ) as crate::composer_pill::Listener)
        } else {
            props.handlers.record.clone()
        };
    render_button(
        props,
        ButtonSpec {
            suffix: "voice-record",
            label: "Dictate",
            content: ButtonContent::Icon(IconName::Mic),
            handler,
            focus: props
                .action_focus
                .cloned()
                .or_else(|| props.focus_handles.map(|handles| handles.voice.clone())),
            tooltip: props
                .disabled_reason
                .clone()
                .unwrap_or_else(|| "Dictate".into()),
            show_shortcut: true,
            variant: ButtonVariant::Ghost,
            pointer_started: hold_press.as_ref().map(|_| pointer_started),
            hold_click_pending: hold_press.as_ref().map(|_| hold_click_pending),
            hold_press,
        },
    )
}

fn render_cancel_control(props: &VoiceControlProps<'_>) -> Option<AnyElement> {
    let label = if props.state == VoiceControlState::Starting {
        "Preparing · Esc to cancel"
    } else {
        "Transcribing · Esc to cancel"
    };
    render_button(
        props,
        ButtonSpec {
            suffix: "voice-cancel",
            label,
            content: ButtonContent::Element(crate::hull_spinner::hull_spinner(
                HULL_SPINNER_INLINE_SIZE,
                true,
                props.cx,
            )),
            handler: props.handlers.cancel.clone(),
            focus: props
                .action_focus
                .cloned()
                .or_else(|| props.focus_handles.map(|handles| handles.voice.clone())),
            tooltip: label.into(),
            show_shortcut: false,
            variant: ButtonVariant::Ghost,
            pointer_started: None,
            hold_click_pending: None,
            hold_press: None,
        },
    )
}

fn render_stop_control(props: &VoiceControlProps<'_>) -> Option<AnyElement> {
    let theme = props.cx.hull_theme();
    let fill: gpui::Hsla = theme.status_error.into();
    let foreground = theme.on_accent.into();
    render_button(
        props,
        ButtonSpec {
            suffix: "voice-stop",
            label: "Stop and transcribe",
            content: ButtonContent::Element(
                Icon::empty()
                    .path("icons/recording-stop.svg")
                    .into_any_element(),
            ),
            handler: props.handlers.stop.clone(),
            focus: props
                .action_focus
                .cloned()
                .or_else(|| props.focus_handles.map(|handles| handles.voice.clone())),
            tooltip: "Stop and transcribe · Esc to cancel".into(),
            show_shortcut: false,
            variant: ButtonVariant::Custom(
                ButtonCustomVariant::new(props.cx)
                    .color(fill)
                    .foreground(foreground)
                    .hover(fill.mix_oklab(foreground, crate::theme::BUTTON_HOVER_BASE_WEIGHT))
                    .active(fill.mix_oklab(foreground, crate::theme::BUTTON_ACTIVE_BASE_WEIGHT)),
            ),
            pointer_started: None,
            hold_click_pending: None,
            hold_press: None,
        },
    )
}
