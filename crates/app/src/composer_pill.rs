use std::{cell::Cell, rc::Rc};

use crate::theme::ActiveHullTheme as _;
use gpui::{
    App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, Render, Window, div,
    prelude::*, px,
};
use gpui_component::{Disableable, input::TextareaState};
use gpui_kit::base::ElementExt as _;
use hull_core::SeatModelRoute;

use crate::keymap::{self, ActionId, KeymapState};
use crate::{dictation::Dictation, voice_controls::VoiceControlState};

mod chips;
#[cfg(target_os = "macos")]
pub(crate) mod control_glass;
mod effort;
mod focus;
mod model_chip;
pub(crate) mod model_menu;
mod model_warning;
mod outline;
mod status;
mod surface;

const MIN_LINES: usize = 3;
const MAX_LINES: usize = 10;
const LINE_HEIGHT: f32 = 20.0;
const APPROX_CHARS_PER_LINE: usize = 72;
const CHIP_LABEL_MAX_CHARS: usize = 29;
const CHIP_MAX_WIDTH: f32 = 240.0;
const CHIP_LABEL_MAX_WIDTH: f32 = 184.0;
pub(crate) type Listener = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
pub(crate) type ModelMenuState = Rc<std::cell::RefCell<Option<Entity<model_menu::ModelMenu>>>>;
pub(crate) type ModelChoiceListener = Rc<dyn Fn(&ModelChoiceTarget, &mut Window, &mut App)>;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ModelMenuNotice {
    Text(String),
    Checking,
    Refreshing,
    SelectionUnavailableWithRoutes,
    SelectionUnavailableNoRoutes,
    PendingModelFailed(Option<String>),
    ModelDetailsUnavailable,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ModelChoiceTarget {
    OpenSettings,
    RefreshSelection,
    RetryDiscovery(tokio_util::sync::CancellationToken),
    Configured(SeatModelRoute),
    Catalog {
        source_route: hull_runtime::RouteId,
        model: String,
    },
}

/// What a model row can honestly say about itself, from real state only.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ModelTag {
    /// The route this seat is running on now.
    Active,
    /// Chosen, applies from the next turn.
    Pending,
    /// The saved model's provider cannot be used right now.
    Offline,
}

impl ModelTag {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Active => "Active",
            Self::Pending => "Pending",
            Self::Offline => "Offline",
        }
    }

    /// What assistive technology hears; Pending also says when it takes effect.
    pub(crate) fn spoken(self) -> &'static str {
        match self {
            Self::Pending => "Pending, applies next turn",
            other => other.label(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum ModelPickerChoiceStyle {
    #[default]
    Standard,
    InlineRetry,
    StandaloneAction,
}

#[derive(Clone, Default, Eq, PartialEq)]
pub(crate) struct ModelPickerChoice {
    pub heading: Option<String>,
    pub label: String,
    /// Safe provider-and-ordinal identity for the configured route, never its route ID.
    pub route_label: Option<String>,
    pub target: Option<ModelChoiceTarget>,
    pub selected: bool,
    /// Prevents selection when a route is unavailable, without requiring reason copy.
    pub disabled: bool,
    pub disabled_reason: Option<String>,
    pub tags: Vec<ModelTag>,
    pub style: ModelPickerChoiceStyle,
}

#[derive(Clone)]
pub(crate) struct ComposerPillFocusHandles {
    pub open_folder: FocusHandle,
    pub model: FocusHandle,
    pub effort: FocusHandle,
    pub provider_settings: FocusHandle,
    pub model_chip_state: Rc<Cell<ModelChipState>>,
    pub voice: FocusHandle,
    pub context_usage: FocusHandle,
    pub voice_discard: FocusHandle,
    pub send: FocusHandle,
    pub attach_file: FocusHandle,
    pub remove_attachment: FocusHandle,
    pub routine: FocusHandle,
    pub recovery_actions: Vec<FocusHandle>,
    pub attachment_recovery: Option<FocusHandle>,
}

/// Recovery actions are labels only: the composer emits the clicked index.
#[derive(Clone)]
pub(crate) struct ComposerRecoveryNotice {
    pub identity: Rc<()>,
    pub message: String,
    pub action_label: String,
    pub actions: Vec<String>,
    pub busy: bool,
    pub inline: bool,
    pub welcome: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum ModelChipState {
    Hidden,
    Ready,
    #[default]
    Quiet,
    Loading,
    Unavailable,
}

#[derive(Clone, Debug)]
pub(crate) enum ComposerErrorAction {
    SaveDraft(std::sync::Arc<str>),
    Edit(hull_core::RunId),
    Copy(hull_core::RunId),
}

/// What the parent has to act on; everything else stays inside the composer.
#[derive(Clone)]
pub(crate) enum ComposerEvent {
    Send,
    Stop,
    OpenFolder,
    AttachFile,
    RemoveAttachment(std::sync::Arc<crate::runtime_data::PendingAttachment>),
    RoutineIntent(bool),
    Retry,
    ErrorAction(ComposerErrorAction),
    ModelMenuOpen(bool),
    ModelChanged(ModelChoiceTarget),
    EffortChanged(hull_runtime::RouteId, Option<hull_runtime::ProviderEffort>),
    RecoveryAction(usize, Rc<()>),
    RetryAttachment(Rc<()>),
}

/// Fixed for the life of one composer.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag switches one independent control on or off"
)]
pub(crate) struct ComposerConfig {
    pub id_prefix: &'static str,
    pub send_label: &'static str,
    pub empty_send_label: &'static str,
    pub max_width: f32,
    pub show_routine: bool,
    pub show_schedule: bool,
    pub show_model_chip: bool,
    pub provider_sign_in: bool,
    pub reserve_model_status_line: bool,
}

/// The composer card's treatment: only the Hull chat has the gradient outline and glow, which is soft at
/// rest and strong while the composer has focus; seat and lead composers keep a plain outline.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum ComposerGlow {
    #[default]
    Plain,
    Hull,
}

/// What only the parent knows, pushed in with `Composer::set_status`.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent control states belong to the parent"
)]
#[derive(Clone, Default)]
pub(crate) struct ComposerStatus {
    pub input_label: String,
    pub initial_history_pending: bool,
    pub show_open_folder: bool,
    pub ordinary_welcome: bool,
    /// Only the Hull chat composer has the gradient outline and glow; seat and lead composers keep a plain outline.
    pub glow: ComposerGlow,
    pub attachment_name: Option<String>,
    pub attachment_identity: Option<std::sync::Arc<crate::runtime_data::PendingAttachment>>,
    pub attachment_disclosure: Option<&'static str>,
    pub attachment_busy: bool,
    pub attachment_recovery: Option<Rc<()>>,
    pub routine_selected: bool,
    pub model: String,
    pub model_provider: Option<&'static str>,
    pub model_chip_state: ModelChipState,
    pub model_status_quiet: bool,
    pub model_status: Option<String>,
    pub model_choices: Vec<ModelPickerChoice>,
    pub model_menu_open: bool,
    pub model_menu: ModelMenuState,
    pub model_menu_status: Option<ModelMenuNotice>,
    pub recovery_notice: Option<ComposerRecoveryNotice>,
    pub error: Option<String>,
    pub error_action: Option<&'static str>,
    pub error_action_identity: Option<ComposerErrorAction>,
    pub notice: Option<String>,
    pub send_disabled_reason: Option<String>,
    pub stop_active: bool,
    pub stop_disabled: bool,
    pub editor_disabled: bool,
    pub host_unavailable: bool,
    pub progress: Option<String>,
    pub sending: bool,
    pub context_usage: Option<hull_runtime::ContextUsageState>,
    pub effort: Option<(hull_runtime::RouteId, Option<hull_runtime::ProviderEffort>)>,
    pub effort_saving: bool,
}

/// A single-surface, multiline composer. It owns no project, seat, or runtime state.
pub(crate) struct Composer {
    config: ComposerConfig,
    status: ComposerStatus,
    editor: Entity<TextareaState>,
    /// Dictates into `editor`. `None` where the composer has no mic, such as Hull chat.
    dictation: Option<Entity<Dictation>>,
    pub(crate) focus: ComposerPillFocusHandles,
}

impl EventEmitter<ComposerEvent> for Composer {}

#[derive(Debug, Eq, PartialEq)]
struct ComposerPillPresentation {
    lines: usize,
    send_disabled: bool,
    send_accessibility_label: String,
}

fn presentation(ask: &str, status: &ComposerStatus, voice_busy: bool) -> ComposerPillPresentation {
    let lines = ask
        .split('\n')
        .map(|line| line.chars().count().max(1).div_ceil(APPROX_CHARS_PER_LINE))
        .sum::<usize>()
        .max(1)
        .clamp(
            if status.attachment_name.is_some() || status.glow == ComposerGlow::Plain {
                2
            } else {
                MIN_LINES
            },
            MAX_LINES,
        );
    let ask_is_empty = ask.trim().is_empty() && status.attachment_name.is_none();
    let send_disabled = status.sending
        || voice_busy
        || status.attachment_busy
        || ask_is_empty
        || status.send_disabled_reason.is_some();
    let send_accessibility_label = if status.sending {
        "Sending message".to_owned()
    } else if voice_busy {
        "Send message unavailable: voice capture or transcription is in progress".to_owned()
    } else if let Some(reason) = &status.send_disabled_reason {
        format!("Send message unavailable: {reason}")
    } else if status.attachment_busy {
        "Send message unavailable: Attaching file".to_owned()
    } else if ask_is_empty {
        "Send message unavailable: Write a message first".to_owned()
    } else {
        "Send message".to_owned()
    };
    ComposerPillPresentation {
        lines,
        send_disabled,
        send_accessibility_label,
    }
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
            open_folder: cx.focus_handle(),
            model: cx.focus_handle(),
            effort: cx.focus_handle(),
            provider_settings: cx.focus_handle(),
            model_chip_state: Rc::new(Cell::new(ModelChipState::Quiet)),
            voice: cx.focus_handle(),
            context_usage: cx.focus_handle(),
            voice_discard: cx.focus_handle(),
            send: cx.focus_handle(),
            attach_file: cx.focus_handle(),
            remove_attachment: cx.focus_handle(),
            routine: cx.focus_handle(),
            recovery_actions: Vec::new(),
            attachment_recovery: None,
        };
        Self {
            config,
            status: ComposerStatus::default(),
            editor,
            dictation,
            focus,
        }
    }

    pub(crate) fn set_schedule_available(
        &mut self,
        available: bool,
        stale_draft: bool,
        cx: &mut Context<Self>,
    ) {
        self.config.show_routine = available || stale_draft;
        self.config.show_schedule = available;
        cx.notify();
    }

    pub(crate) fn set_status(&mut self, status: ComposerStatus, cx: &mut Context<Self>) {
        self.status = status;
        cx.notify();
    }

    pub(crate) fn contains_focus(&self, window: &Window, cx: &App) -> bool {
        let focus = &self.focus;
        [
            &self.editor.read(cx).focus_handle(cx),
            &focus.open_folder,
            &focus.model,
            &focus.effort,
            &focus.voice,
            &focus.send,
            &focus.attach_file,
            &focus.remove_attachment,
            &focus.routine,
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

    pub(crate) fn dictation(&self) -> Option<&Entity<Dictation>> {
        self.dictation.as_ref()
    }

    fn voice_state(&self, cx: &App) -> VoiceControlState {
        self.dictation
            .as_ref()
            .map_or(VoiceControlState::Hidden, |dictation| {
                dictation.read(cx).control_state(cx)
            })
    }

    fn sync_recovery_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prefix = self.config.id_prefix;
        self.focus.recovery_actions = self
            .status
            .recovery_notice
            .as_ref()
            .filter(|notice| !notice.busy && !notice.actions.is_empty())
            .map(|notice| {
                window
                    .use_keyed_state(
                        format!(
                            "{prefix}.recovery-action-{:p}",
                            Rc::as_ptr(&notice.identity)
                        ),
                        cx,
                        |_, cx| cx.focus_handle(),
                    )
                    .read(cx)
                    .clone()
            })
            .into_iter()
            .collect();
        self.focus.attachment_recovery = self.status.attachment_recovery.as_ref().map(|identity| {
            window
                .use_keyed_state(
                    format!("{prefix}.attachment-recovery-{:p}", Rc::as_ptr(identity)),
                    cx,
                    |_, cx| cx.focus_handle(),
                )
                .read(cx)
                .clone()
        });
    }

    fn configure_send_accessibility_label(
        &self,
        ask: &str,
        presentation: &mut ComposerPillPresentation,
    ) {
        let (config, status) = (&self.config, &self.status);
        presentation.send_accessibility_label = if status.stop_active {
            "Stop response".to_owned()
        } else if status.sending {
            format!("Sending {}", config.send_label.to_lowercase())
        } else if let Some(reason) = status.send_disabled_reason.as_deref() {
            format!("{} unavailable: {reason}", config.send_label)
        } else if ask.trim().is_empty() && status.attachment_name.is_none() {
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
        self.sync_recovery_focus(window, cx);
        let editor = self.editor.read(cx);
        let ask = editor.value().to_string();
        let voice_busy = self.voice_state(cx).is_busy();
        let status = &self.status;
        let mut presentation = presentation(&ask, status, voice_busy);
        if status.stop_active {
            presentation.send_disabled = status.stop_disabled;
        }
        self.configure_send_accessibility_label(&ask, &mut presentation);
        let editor_height = px(LINE_HEIGHT * presentation.lines as f32
            + if status.attachment_name.is_some() {
                20.0
            } else if status.glow == ComposerGlow::Plain && presentation.lines == 2 {
                16.0
            } else {
                0.0
            });
        let dictate_shortcut = cx
            .try_global::<KeymapState>()
            .and_then(|keymap| keymap::display_state_chord(ActionId::Dictate, keymap));
        let toolbar = self.toolbar(window, &presentation, dictate_shortcut, cx);
        let focus_order = if status.initial_history_pending {
            vec![self.editor.read(cx).focus_handle(cx)]
        } else {
            self.focus_order(&presentation, cx)
        };
        let mut status_messages = if status.initial_history_pending {
            Vec::new()
        } else {
            self.status_messages(window, cx)
        };
        if self.status.error_action.is_some()
            && let Some(error) = self.error_view(cx)
        {
            status_messages.push(error.into_any_element());
        }
        if !status.initial_history_pending
            && let Some(identity) = status.attachment_recovery.clone()
        {
            let retry = crate::components::action_button(
                format!(
                    "composer-attachment-content-retry-{:p}",
                    Rc::as_ptr(&identity)
                ),
                crate::components::ActionVariant::Outline,
                crate::components::ActionSize::Small,
            )
            .accessibility_id("composer-attachment-content-retry")
            .label("Retry")
            .disabled(self.status.attachment_busy || self.status.sending)
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(ComposerEvent::RetryAttachment(identity.clone()));
            }));
            if let Some(focus) = &self.focus.attachment_recovery {
                let retry = crate::components::inset_focus_control(
                    retry,
                    focus,
                    window,
                    cx,
                    (crate::theme::CONTROL_RADIUS, true),
                );
                status_messages.push(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(crate::theme::spacing::SM))
                        .child(crate::components::error_message(
                            "composer-attachment-content-retry.message".into(),
                            "Couldn’t open the file picker.".into(),
                            cx,
                        ))
                        .child(retry)
                        .into_any_element(),
                );
            }
        }
        let attachment_tray = self.attachment_tray(window, cx);
        let pill = self
            .surface(
                editor_height,
                window,
                voice_busy,
                status_messages,
                attachment_tray,
                cx,
            )
            // Status above the editor keeps both the editor and toolbar fixed as it changes.
            .when(!status.initial_history_pending, |pill| pill.child(toolbar))
            .when(status.show_open_folder, |pill| {
                pill.on_prepaint(gpui_kit::base::Root::observe_actionable_bounds)
            });
        let open_folder = (!status.initial_history_pending)
            .then(|| self.open_folder_element(window, cx))
            .flatten();
        let composer = self.container(open_folder, pill);
        // First-run controls sit in the Welcome column, not at the window bottom.
        let anchor_above = !status.show_open_folder;
        self.attach_focus_handlers(composer, focus_order, cx).when(
            !status.ordinary_welcome,
            |composer| {
                composer.on_prepaint(move |bounds, window, cx| {
                    gpui_kit::base::Root::observe_content_obstruction(
                        bounds,
                        anchor_above,
                        window,
                        cx,
                    );
                })
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{focus::*, *};

    #[test]
    fn actionless_recovery_notice_does_not_render_a_blank_control() {
        let notice = ComposerRecoveryNotice {
            identity: Rc::new(()),
            welcome: false,
            message: "The run state is unknown.".to_owned(),
            action_label: String::new(),
            actions: Vec::new(),
            busy: false,
            inline: false,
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
        let empty = presentation("  ", &ComposerStatus::default(), false);
        assert!(empty.send_disabled);
        assert_eq!(
            empty.send_accessibility_label,
            "Send message unavailable: Write a message first"
        );

        let filled = presentation("Ship the feature", &ComposerStatus::default(), false);
        assert!(!filled.send_disabled);
        assert_eq!(filled.send_accessibility_label, "Send message");
    }

    #[test]
    fn seats_loading_disables_send_without_an_inline_warning() {
        let status = ComposerStatus {
            send_disabled_reason: Some("Available seats are still loading.".to_owned()),
            ..Default::default()
        };
        let state = presentation("Ship the feature", &status, false);
        assert!(state.send_disabled);
        assert!(
            state
                .send_accessibility_label
                .contains("Available seats are still loading")
        );
    }

    #[test]
    fn sending_state_disables_send_and_announces_progress() {
        let status = ComposerStatus {
            sending: true,
            ..Default::default()
        };
        let state = presentation("Ship the feature", &status, false);
        assert!(state.send_disabled);
        assert_eq!(state.send_accessibility_label, "Sending message");
    }

    #[test]
    fn welcome_composer_keeps_the_hull_three_line_minimum_and_grows() {
        let status = ComposerStatus {
            glow: ComposerGlow::Hull,
            show_open_folder: true,
            ..Default::default()
        };
        assert_eq!(presentation("", &status, false).lines, 3);
        assert_eq!(
            presentation("one\ntwo\nthree\nfour", &status, false).lines,
            4
        );
    }

    #[test]
    fn attached_draft_grows_for_a_trailing_empty_line() {
        let status = ComposerStatus {
            attachment_name: Some("notes.txt".to_owned()),
            ..Default::default()
        };
        assert_eq!(presentation("one\ntwo\n", &status, false).lines, 3);
    }

    #[test]
    fn attachment_alone_is_sendable_and_file_reading_disables_send() {
        let mut status = ComposerStatus {
            attachment_name: Some("notes.txt".to_owned()),
            ..Default::default()
        };
        let ready = presentation("", &status, false);
        assert!(!ready.send_disabled);
        assert_eq!(ready.send_accessibility_label, "Send message");

        status.attachment_busy = true;
        let reading = presentation("", &status, false);
        assert!(reading.send_disabled);
        assert_eq!(
            reading.send_accessibility_label,
            "Send message unavailable: Attaching file"
        );
    }
}
