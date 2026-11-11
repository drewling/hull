use std::{cell::Cell, rc::Rc};

use crate::theme::ActiveHullTheme as _;
use gpui::{
    App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, Render, Window, div,
    prelude::*, px,
};
use gpui_component::input::TextareaState;
use hull_core::SeatModelTarget;

use crate::keymap::{self, ActionId, KeymapState};
use crate::theme::spacing;
use crate::{dictation::Dictation, voice_controls::VoiceControlState};

mod chips;
mod focus;
mod model_chip;
mod model_menu;
mod status;
mod surface;

const MIN_LINES: usize = 3;
const MAX_LINES: usize = 10;
const LINE_HEIGHT: f32 = 20.0;
const APPROX_CHARS_PER_LINE: usize = 72;
const CHIP_LABEL_MAX_CHARS: usize = 29;
const CHIP_MAX_WIDTH: f32 = 240.0;
const CHIP_LABEL_MAX_WIDTH: f32 = 184.0;
pub(crate) const NEW_WORK_EXAMPLES: [(&str, &str); 3] = [
    ("Fix a bug", "Fix this bug: "),
    (
        "Review a change",
        "Review the latest change and list any problems.",
    ),
    (
        "Explain this project",
        "Explain how this project is organised and where to start.",
    ),
];

pub(crate) type Listener = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
pub(crate) type ModelMenuState = Rc<std::cell::RefCell<Option<Entity<model_menu::ModelMenu>>>>;
pub(crate) type ModelChoiceListener = Rc<dyn Fn(&SeatModelTarget, &mut Window, &mut App)>;

#[derive(Clone)]
pub(crate) struct ModelPickerChoice {
    pub label: String,
    pub detail: String,
    pub target: Option<SeatModelTarget>,
    pub selected: bool,
    pub disabled_reason: Option<String>,
}

#[derive(Clone)]
pub(crate) struct ComposerPillFocusHandles {
    pub close: FocusHandle,
    pub project: FocusHandle,
    pub seat: FocusHandle,
    pub model: FocusHandle,
    pub provider_settings: FocusHandle,
    pub model_chip_state: Rc<Cell<ModelChipState>>,
    pub voice: FocusHandle,
    pub voice_cancel: FocusHandle,
    pub voice_stop: FocusHandle,
    pub voice_discard: FocusHandle,
    pub send: FocusHandle,
    pub retry: FocusHandle,
    pub routine: FocusHandle,
    pub schedule: FocusHandle,
    pub examples: Vec<FocusHandle>,
    pub recovery_actions: Vec<FocusHandle>,
}

/// Recovery actions are labels only: the composer emits the clicked index.
#[derive(Clone)]
pub(crate) struct ComposerRecoveryNotice {
    pub message: String,
    pub action_label: String,
    pub actions: Vec<String>,
    pub busy: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ComposerFocusMode {
    Modal,
    Inline,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum ModelChipState {
    Ready,
    #[default]
    Quiet,
    Loading,
    Unavailable,
}

/// What the parent has to act on; everything else stays inside the composer.
#[derive(Clone)]
pub(crate) enum ComposerEvent {
    Send,
    Stop,
    Close,
    Project,
    Seat,
    RoutineIntent(bool),
    Retry,
    Example(usize),
    ModelMenuOpen(bool),
    ModelChanged(SeatModelTarget),
    RecoveryAction(usize),
}

/// Fixed for the life of one composer.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag switches one independent control on or off"
)]
pub(crate) struct ComposerConfig {
    pub id_prefix: &'static str,
    pub title: Option<&'static str>,
    pub show_examples: bool,
    pub input_size: f32,
    pub send_label: &'static str,
    pub empty_send_label: &'static str,
    pub max_width: f32,
    pub show_routine: bool,
    pub show_schedule: bool,
    pub show_model_chip: bool,
    pub provider_sign_in: bool,
    pub reserve_model_status_line: bool,
    pub focus_mode: ComposerFocusMode,
}

/// What only the parent knows, pushed in with `Composer::set_status`.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent control states belong to the parent"
)]
#[derive(Clone, Default)]
pub(crate) struct ComposerStatus {
    pub input_label: String,
    pub project: Option<String>,
    pub seat: Option<String>,
    pub routine_selected: bool,
    pub model: String,
    pub model_chip_state: ModelChipState,
    pub model_status_quiet: bool,
    pub model_status: Option<String>,
    pub model_choices: Vec<ModelPickerChoice>,
    pub model_menu_open: bool,
    pub model_menu: ModelMenuState,
    pub model_menu_status: Option<String>,
    pub recovery_notice: Option<ComposerRecoveryNotice>,
    pub error: Option<String>,
    pub retry_button: bool,
    pub notice: Option<String>,
    pub send_disabled_reason: Option<String>,
    pub stop_active: bool,
    pub stop_disabled: bool,
    pub context_usage: Option<hull_runtime::ContextUsage>,
    pub editor_disabled: bool,
    pub progress: Option<String>,
    pub sending: bool,
}

/// A single-surface, multiline composer. It owns no project, seat, or runtime state.
pub(crate) struct Composer {
    config: ComposerConfig,
    status: ComposerStatus,
    editor: Entity<TextareaState>,
    /// Dictates into `editor`. `None` where the composer has no mic, such as Hull chat.
    dictation: Option<Entity<Dictation>>,
    focus: ComposerPillFocusHandles,
}

impl EventEmitter<ComposerEvent> for Composer {}

#[derive(Debug, Eq, PartialEq)]
struct ComposerPillPresentation {
    lines: usize,
    ask_is_empty: bool,
    send_disabled: bool,
    send_accessibility_label: String,
}

fn presentation(
    ask: &str,
    sending: bool,
    voice_busy: bool,
    disabled_reason: Option<&str>,
) -> ComposerPillPresentation {
    let lines = ask
        .lines()
        .map(|line| line.chars().count().max(1).div_ceil(APPROX_CHARS_PER_LINE))
        .sum::<usize>()
        .max(1)
        .clamp(MIN_LINES, MAX_LINES);
    let ask_is_empty = ask.trim().is_empty();
    let send_disabled = sending || voice_busy || ask_is_empty || disabled_reason.is_some();
    let send_accessibility_label = if sending {
        "Sending work".to_owned()
    } else if voice_busy {
        "Send work unavailable: voice capture or transcription is in progress".to_owned()
    } else if let Some(reason) = disabled_reason {
        format!("Send work unavailable: {reason}")
    } else if ask_is_empty {
        "Send work unavailable: Write a task to start".to_owned()
    } else {
        "Send work".to_owned()
    };
    ComposerPillPresentation {
        lines,
        ask_is_empty,
        send_disabled,
        send_accessibility_label,
    }
}

fn context_usage_details(usage: hull_runtime::ContextUsage) -> (Option<u64>, String) {
    let percent = match (usage.last_response_tokens, usage.context_window_tokens) {
        (Some(tokens), Some(capacity)) if capacity > 0 => {
            Some((u128::from(tokens) * 100 / u128::from(capacity)).min(100) as u64)
        }
        _ => None,
    };
    let mut details = match (usage.last_response_tokens, usage.context_window_tokens) {
        (Some(tokens), Some(capacity)) if capacity > 0 => format!(
            "Latest response: {tokens} reported prompt and output tokens of {capacity} context tokens; not a next-request estimate"
        ),
        (Some(tokens), _) => format!(
            "Latest response: {tokens} reported prompt and output tokens; context limit unknown"
        ),
        (_, Some(capacity)) if capacity > 0 => {
            format!("Latest response usage unknown; context limit is {capacity} tokens")
        }
        _ => "Latest response context usage unknown".to_owned(),
    };
    if let Some(cache_hit_percent) = usage.cache_hit_percent {
        details.push_str(&format!("; cache hit rate {cache_hit_percent}%"));
    }
    (percent, details)
}

impl Composer {
    pub(crate) fn new(
        config: ComposerConfig,
        editor: Entity<TextareaState>,
        dictation: Option<Entity<Dictation>>,
        cx: &mut Context<Self>,
    ) -> Self {
        if let Some(dictation) = &dictation {
            cx.observe(dictation, |_, _, cx| cx.notify()).detach();
        }
        let focus = ComposerPillFocusHandles {
            close: cx.focus_handle(),
            project: cx.focus_handle(),
            seat: cx.focus_handle(),
            model: cx.focus_handle(),
            provider_settings: cx.focus_handle(),
            model_chip_state: Rc::new(Cell::new(ModelChipState::Quiet)),
            voice: cx.focus_handle(),
            voice_cancel: cx.focus_handle(),
            voice_stop: cx.focus_handle(),
            voice_discard: cx.focus_handle(),
            send: cx.focus_handle(),
            retry: cx.focus_handle(),
            routine: cx.focus_handle(),
            schedule: cx.focus_handle(),
            examples: (0..NEW_WORK_EXAMPLES.len())
                .map(|_| cx.focus_handle())
                .collect(),
            recovery_actions: Vec::new(),
        };
        Self {
            config,
            status: ComposerStatus::default(),
            editor,
            dictation,
            focus,
        }
    }

    pub(crate) fn set_status(&mut self, status: ComposerStatus, cx: &mut Context<Self>) {
        self.status = status;
        cx.notify();
    }

    pub(crate) fn contains_focus(&self, window: &Window, cx: &App) -> bool {
        let focus = &self.focus;
        [
            &self.editor.read(cx).focus_handle(cx),
            &focus.project,
            &focus.seat,
            &focus.model,
            &focus.voice,
            &focus.send,
            &focus.retry,
            &focus.routine,
            &focus.schedule,
        ]
        .into_iter()
        .chain(&focus.recovery_actions)
        .any(|handle| handle.is_focused(window))
    }

    pub(crate) fn recovery_action_focused(&self, window: &Window) -> bool {
        self.focus
            .recovery_actions
            .iter()
            .any(|handle| handle.is_focused(window))
    }

    pub(crate) fn focus_handles(&self) -> &ComposerPillFocusHandles {
        &self.focus
    }

    pub(crate) fn dictation(&self) -> Option<&Entity<Dictation>> {
        self.dictation.as_ref()
    }

    fn voice_state(&self, cx: &App) -> VoiceControlState {
        crate::voice_controls::capture_fixture_state().unwrap_or_else(|| {
            self.dictation
                .as_ref()
                .map_or(VoiceControlState::Hidden, |dictation| {
                    dictation.read(cx).control_state(cx)
                })
        })
    }

    fn is_new_work(&self) -> bool {
        self.config.send_label == "Send work"
    }

    fn sync_recovery_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let count = usize::from(
            self.status
                .recovery_notice
                .as_ref()
                .is_some_and(|notice| !notice.busy && !notice.actions.is_empty()),
        );
        let prefix = self.config.id_prefix;
        self.focus.recovery_actions = (0..count)
            .map(|index| {
                window
                    .use_keyed_state(format!("{prefix}.recovery-action-{index}"), cx, |_, cx| {
                        cx.focus_handle()
                    })
                    .read(cx)
                    .clone()
            })
            .collect();
    }

    fn configure_send_accessibility_label(
        &self,
        ask: &str,
        presentation: &mut ComposerPillPresentation,
    ) {
        let (config, status) = (&self.config, &self.status);
        if self.is_new_work() {
            return;
        }
        presentation.send_accessibility_label = if status.stop_active {
            "Stop response".to_owned()
        } else if status.sending {
            format!("Sending {}", config.send_label.to_lowercase())
        } else if let Some(reason) = status.send_disabled_reason.as_deref() {
            format!("{} unavailable: {reason}", config.send_label)
        } else if ask.trim().is_empty() {
            config.empty_send_label.to_owned()
        } else if presentation.send_disabled {
            format!("{} unavailable", config.send_label)
        } else {
            config.send_label.to_owned()
        };
    }
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        self.sync_recovery_focus(window, cx);
        let editor = self.editor.read(cx);
        let ask = editor.value().to_string();
        let editor_focused = editor.focus_handle(cx).is_focused(window);
        let rendered_voice_state = self.voice_state(cx);
        let voice_busy = rendered_voice_state.is_busy();
        let status = &self.status;
        let composer_focus_active = editor_focused
            && !status.sending
            && !voice_busy
            && status.send_disabled_reason.is_none();
        let mut presentation = presentation(
            &ask,
            status.sending,
            voice_busy,
            status.send_disabled_reason.as_deref(),
        );
        if status.stop_active {
            presentation.send_disabled = status.stop_disabled;
        }
        self.configure_send_accessibility_label(&ask, &mut presentation);
        let editor_height =
            px(std::iter::repeat_n(LINE_HEIGHT, presentation.lines).sum::<f32>() + 12.0);
        let examples_visible = self.config.show_examples && presentation.ask_is_empty;
        let examples_interactive = examples_visible && !voice_busy && !self.status.sending;
        let dictate_shortcut = cx
            .try_global::<KeymapState>()
            .and_then(|keymap| keymap::display_state_chord(ActionId::Dictate, keymap));
        let toolbar = self.toolbar(window, &presentation, dictate_shortcut, cx);
        let focus_order =
            self.focus_order(&presentation, examples_visible, examples_interactive, cx);
        let status_messages = self.status_messages(window, cx.reduce_motion(), cx);
        let recovery_notice = self.recovery_notice_element(window, cx);
        let examples = self.example_buttons(examples_visible, examples_interactive, window, cx);
        let border = if composer_focus_active {
            theme.accent
        } else if self.is_new_work()
            && rendered_voice_state == VoiceControlState::Recording
            && theme.dark
        {
            theme.border_strong
        } else {
            theme.border
        };
        let mut pill = self.surface(editor_height, voice_busy, border, cx);
        if editor_focused {
            pill = pill.border_2().border_color(theme.focus);
        }
        let pill = pill
            .child(toolbar)
            .children(status_messages)
            .when_some(self.error_view(window, cx), gpui::ParentElement::child);
        let composer = self.container(recovery_notice, pill, examples);
        self.attach_focus_handlers(composer, focus_order)
    }
}

#[cfg(test)]
mod tests {
    use super::{focus::*, *};

    #[test]
    fn context_usage_details_show_measured_fill_and_unknown_capacity_honestly() {
        assert_eq!(
            context_usage_details(hull_runtime::ContextUsage {
                last_response_tokens: Some(850),
                context_window_tokens: Some(1_000),
                cache_hit_percent: Some(25),
            }),
            (
                Some(85),
                "Latest response: 850 reported prompt and output tokens of 1000 context tokens; not a next-request estimate; cache hit rate 25%".to_owned()
            )
        );
        assert_eq!(
            context_usage_details(hull_runtime::ContextUsage::default()),
            (None, "Latest response context usage unknown".to_owned())
        );
    }

    #[test]
    fn example_prompts_keep_their_labels_and_approved_starters() {
        assert_eq!(
            NEW_WORK_EXAMPLES,
            [
                ("Fix a bug", "Fix this bug: "),
                (
                    "Review a change",
                    "Review the latest change and list any problems."
                ),
                (
                    "Explain this project",
                    "Explain how this project is organised and where to start."
                ),
            ]
        );
    }

    #[test]
    fn actionless_recovery_notice_does_not_render_a_blank_control() {
        let notice = ComposerRecoveryNotice {
            message: "The run state is unknown.".to_owned(),
            action_label: String::new(),
            actions: Vec::new(),
            busy: false,
        };

        assert!(!status::recovery_action_is_visible(&notice));

        let busy = ComposerRecoveryNotice {
            action_label: "Working…".to_owned(),
            busy: true,
            ..notice
        };
        assert!(status::recovery_action_is_visible(&busy));
    }

    #[test]
    fn model_focus_tracks_the_action_available_in_each_chip_state() {
        let target =
            |state, menu, settings, policy| model_focus_target(state, menu, settings, policy);
        let prefer = UnavailablePickerPolicy::PreferProviderSettings;
        assert_eq!(
            target(ModelChipState::Ready, true, true, prefer),
            Some(ModelFocusTarget::Picker)
        );
        assert_eq!(
            target(ModelChipState::Quiet, true, true, prefer),
            Some(ModelFocusTarget::Picker)
        );
        assert_eq!(target(ModelChipState::Loading, true, true, prefer), None);
        assert_eq!(
            target(ModelChipState::Unavailable, true, true, prefer),
            Some(ModelFocusTarget::ProviderSettings),
            "the unavailable chip yields to its separate sign-in action"
        );
        assert_eq!(
            target(
                ModelChipState::Unavailable,
                true,
                true,
                UnavailablePickerPolicy::KeepPicker
            ),
            Some(ModelFocusTarget::Picker)
        );
        assert_eq!(
            target(ModelChipState::Unavailable, false, true, prefer),
            Some(ModelFocusTarget::ProviderSettings),
            "provider settings remain available when the model menu cannot open"
        );
        assert_eq!(
            target(ModelChipState::Unavailable, true, false, prefer),
            Some(ModelFocusTarget::Picker),
            "the unavailable model remains keyboard-accessible without a sign-in action"
        );
    }

    #[test]
    fn empty_ask_disables_send_until_work_is_described() {
        let empty = presentation("  ", false, false, None);
        assert!(empty.send_disabled);
        assert_eq!(
            empty.send_accessibility_label,
            "Send work unavailable: Write a task to start"
        );

        let filled = presentation("Ship the feature", false, false, None);
        assert!(!filled.send_disabled);
        assert_eq!(filled.send_accessibility_label, "Send work");
    }

    #[test]
    fn seats_loading_disables_send_without_an_inline_warning() {
        let state = presentation(
            "Ship the feature",
            false,
            false,
            Some("Available seats are still loading."),
        );
        assert!(state.send_disabled);
        assert!(
            state
                .send_accessibility_label
                .contains("Available seats are still loading")
        );
    }

    #[test]
    fn sending_state_disables_send_and_announces_progress() {
        let state = presentation("Ship the feature", true, false, None);
        assert!(state.send_disabled);
        assert_eq!(state.send_accessibility_label, "Sending work");
    }
}
