use std::{cell::Cell, rc::Rc};

use crate::theme::ActiveHullTheme as _;
use gpui::{
    App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, Render, Window, div,
    prelude::*, px,
};
use gpui_component::input::TextareaState;
use hull_core::SeatModelRoute;

use crate::keymap::{self, ActionId, KeymapState};
use crate::{dictation::Dictation, voice_controls::VoiceControlState};

mod chips;
#[cfg(target_os = "macos")]
pub(crate) mod control_glass;
mod focus;
mod model_chip;
pub(crate) mod model_menu;
mod outline;
mod route_settings;
mod status;
mod surface;

const MIN_LINES: usize = 3;
const LINE_HEIGHT: f32 = 20.0;
const CHIP_LABEL_MAX_CHARS: usize = 29;
const CHIP_MAX_WIDTH: f32 = 240.0;
const CHIP_LABEL_MAX_WIDTH: f32 = 184.0;
pub(crate) type Listener = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
pub(crate) type ModelMenuState = Rc<std::cell::RefCell<Option<Entity<model_menu::ModelMenu>>>>;
pub(crate) type ModelChoiceListener = Rc<dyn Fn(&ModelChoiceTarget, &mut Window, &mut App)>;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ModelChoiceTarget {
    OpenSettings,
    /// Enable this newly discovered OpenAI model on its signed-in credential route first.
    ManageDiscovered {
        route: String,
        model: String,
    },
    /// Reload the saved selection and ask the connected providers for their models again.
    Refresh,
    Configured(SeatModelRoute),
}

#[derive(Clone, Default, Eq, PartialEq)]
pub(crate) struct ModelPickerChoice {
    pub heading: Option<String>,
    pub label: String,
    /// Safe provider-and-ordinal identity for the configured route, never its route ID.
    pub route_label: Option<String>,
    /// The model ID only distinguishes otherwise identical model rows.
    pub model_id: Option<String>,
    pub target: Option<ModelChoiceTarget>,
    pub selected: bool,
    pub disabled: bool,
}

impl ModelPickerChoice {
    /// A row that chooses a model, as opposed to an action such as refresh or manage providers.
    pub(crate) fn is_model(&self) -> bool {
        matches!(
            self.target,
            Some(ModelChoiceTarget::Configured(_) | ModelChoiceTarget::ManageDiscovered { .. })
        )
    }
}

#[derive(Clone)]
pub(crate) struct ComposerPillFocusHandles {
    pub open_folder: FocusHandle,
    pub model: FocusHandle,
    pub effort: FocusHandle,
    pub speed: FocusHandle,
    pub provider_settings: FocusHandle,
    pub model_chip_state: Rc<Cell<ModelChipState>>,
    pub voice: FocusHandle,
    pub context_usage: FocusHandle,
    pub voice_discard: FocusHandle,
    pub send: FocusHandle,
    pub attach_file: FocusHandle,
    /// One per attached file, in tray order; grown as files are added.
    pub remove_attachments: Vec<FocusHandle>,
    pub remove_context: FocusHandle,
    pub routine: FocusHandle,
    pub recovery_actions: Vec<FocusHandle>,
}

/// Recovery actions are labels only: the composer emits the clicked index.
#[derive(Clone)]
pub(crate) struct ComposerRecoveryNotice {
    pub identity: Rc<()>,
    pub message: String,
    /// The welcome card's title and description, shown in place of the inline message.
    pub card: (String, String),
    pub action_label: String,
    pub actions: Vec<String>,
    pub busy: bool,
    pub inline: bool,
    pub welcome: bool,
}

impl PartialEq for ComposerRecoveryNotice {
    /// A replaced notice differs by identity, so a click on the old one is never taken for the new.
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.identity, &other.identity)
            && self.message == other.message
            && self.card == other.card
            && self.action_label == other.action_label
            && self.actions == other.actions
            && (self.busy, self.inline, self.welcome) == (other.busy, other.inline, other.welcome)
    }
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

impl PartialEq for ComposerErrorAction {
    /// A save error is the same one only when it is the same allocation, as the retry check treats it.
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::SaveDraft(left), Self::SaveDraft(right)) => std::sync::Arc::ptr_eq(left, right),
            (Self::Edit(left), Self::Edit(right)) | (Self::Copy(left), Self::Copy(right)) => {
                left == right
            }
            _ => false,
        }
    }
}

/// What the parent has to act on; everything else stays inside the composer.
#[derive(Clone)]
pub(crate) enum ComposerEvent {
    Send,
    Stop,
    OpenFolder,
    AttachFile,
    /// Pasted image data or copied files, to attach instead of inserting as text.
    Paste(gpui::ClipboardItem),
    RemoveAttachment(std::sync::Arc<crate::runtime_data::PendingAttachment>),
    RemoveContext,
    RoutineIntent(bool),
    Retry,
    ErrorAction(ComposerErrorAction),
    ModelMenuOpen(bool),
    ModelChanged(ModelChoiceTarget),
    EffortChanged(hull_runtime::RouteId, Option<hull_runtime::ProviderEffort>),
    SpeedChanged(hull_runtime::RouteId, Option<String>),
    RecoveryAction(usize, Rc<()>),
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
#[derive(Clone, Default, PartialEq)]
pub(crate) struct ComposerStatus {
    pub input_label: String,
    pub initial_history_pending: bool,
    pub show_open_folder: bool,
    /// Only the Hull chat composer has the gradient outline and glow; seat and lead composers keep a plain outline.
    pub glow: ComposerGlow,
    pub attachments: Vec<std::sync::Arc<crate::runtime_data::PendingAttachment>>,
    /// What the next message carries besides the draft, such as a result being followed up,
    /// shown as a removable chip ahead of the files.
    pub context: Option<String>,
    pub attachment_busy: bool,
    /// The parent shows failures itself, below the composer, instead of as toasts.
    pub inline_messages: bool,
    pub routine_selected: bool,
    pub model: String,
    pub model_provider: Option<&'static str>,
    pub model_chip_state: ModelChipState,
    pub model_choices: Vec<ModelPickerChoice>,
    pub model_menu_open: bool,
    pub compact_model_menu: bool,
    pub model_menu: ModelMenuState,
    pub recovery_notice: Option<ComposerRecoveryNotice>,
    pub error: Option<String>,
    /// Send failures shown in the transcript keep the compact toast; other errors show in full.
    pub error_in_transcript: bool,
    pub error_action: Option<&'static str>,
    pub error_action_identity: Option<ComposerErrorAction>,
    pub notice: Option<String>,
    pub send_disabled_reason: Option<String>,
    pub stop_active: bool,
    /// No turn is running but commands are, which Stop ends while the composer is empty.
    pub stop_commands: bool,
    pub stop_disabled: bool,
    pub editor_disabled: bool,
    pub host_unavailable: bool,
    pub progress: Option<String>,
    pub sending: bool,
    pub context_usage: Option<crate::transcript::ContextUsage>,
    pub auto_compact_percent: u8,
    /// The selected model's catalog limit while response usage is unknown.
    pub context_window_tokens: Option<u32>,
    pub effort: Option<(hull_runtime::RouteId, Option<hull_runtime::ProviderEffort>)>,
    pub effort_saving: bool,
    /// Effort levels the selected model advertises; the effort control shows only when there are some.
    pub effort_levels: Vec<hull_runtime::ProviderEffort>,
    /// The seat's saved speed; the control shows only when the model offers a faster one.
    pub speed: Option<(hull_runtime::RouteId, Option<String>)>,
    pub speed_saving: bool,
    pub speeds: Vec<hull_runtime::ProviderSpeed>,
}

/// A single-surface, multiline composer. It owns no project, seat, or runtime state.
pub(crate) struct Composer {
    config: ComposerConfig,
    status: ComposerStatus,
    editor: Entity<TextareaState>,
    /// Dictates into `editor`. `None` where the composer has no mic, such as Hull chat.
    dictation: Option<Entity<Dictation>>,
    /// The messages currently owed to the user: toasts, never rows inside the pill.
    message_toasts: [Option<status::ComposerMessage>; 2],
    toast_window: Option<gpui::AnyWindowHandle>,
    pub(crate) focus: ComposerPillFocusHandles,
}

impl EventEmitter<ComposerEvent> for Composer {}

#[derive(Debug, Eq, PartialEq)]
struct ComposerPillPresentation {
    send_disabled: bool,
    send_accessibility_label: String,
    /// The send button stops instead.
    stop: bool,
}

fn presentation(ask: &str, status: &ComposerStatus, voice_busy: bool) -> ComposerPillPresentation {
    let ask_is_empty = ask.trim().is_empty() && status.attachments.is_empty();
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
        stop: status.stop_active || (status.stop_commands && ask_is_empty),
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
            speed: cx.focus_handle(),
            provider_settings: cx.focus_handle(),
            model_chip_state: Rc::new(Cell::new(ModelChipState::Quiet)),
            voice: cx.focus_handle(),
            context_usage: cx.focus_handle(),
            voice_discard: cx.focus_handle(),
            send: cx.focus_handle(),
            attach_file: cx.focus_handle(),
            remove_attachments: Vec::new(),
            remove_context: cx.focus_handle(),
            routine: cx.focus_handle(),
            recovery_actions: Vec::new(),
        };
        Self {
            config,
            status: ComposerStatus::default(),
            editor,
            dictation,
            message_toasts: [None, None],
            toast_window: None,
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
        if self.status == status {
            return;
        }
        let handles = &mut self.focus.remove_attachments;
        handles.extend((handles.len()..status.attachments.len()).map(|_| cx.focus_handle()));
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
            &focus.speed,
            &focus.voice,
            &focus.send,
            &focus.attach_file,
            &focus.remove_context,
            &focus.routine,
        ]
        .into_iter()
        .chain(&focus.remove_attachments)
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
    }

    fn configure_send_accessibility_label(
        &self,
        ask: &str,
        presentation: &mut ComposerPillPresentation,
    ) {
        let (config, status) = (&self.config, &self.status);
        presentation.send_accessibility_label = if status.stop_active {
            "Stop response".to_owned()
        } else if presentation.stop {
            "Stop background commands".to_owned()
        } else if status.sending {
            format!("Sending {}", config.send_label.to_lowercase())
        } else if let Some(reason) = status.send_disabled_reason.as_deref() {
            format!("{} unavailable: {reason}", config.send_label)
        } else if ask.trim().is_empty() && status.attachments.is_empty() {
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
        self.sync_message_toasts(window, cx);
        let editor = self.editor.read(cx);
        let ask = editor.value().to_string();
        let voice_busy = self.voice_state(cx).is_busy();
        let status = &self.status;
        let mut presentation = presentation(&ask, status, voice_busy);
        if presentation.stop {
            presentation.send_disabled = status.stop_disabled;
        }
        self.configure_send_accessibility_label(&ask, &mut presentation);
        // Fixed height: the editor scrolls instead of growing, and an attachment chip sits inside it,
        // so the composer never shifts layout.
        let editor_height = px(LINE_HEIGHT * MIN_LINES as f32);
        let editor_height = if status.model_menu_open && status.compact_model_menu {
            editor_height.min(px(LINE_HEIGHT * 2.))
        } else {
            editor_height
        };
        let dictate_shortcut = cx
            .try_global::<KeymapState>()
            .and_then(|keymap| keymap::display_state_chord(ActionId::Dictate, keymap));
        let toolbar = self.toolbar(window, &presentation, dictate_shortcut, cx);
        let focus_order = if status.initial_history_pending {
            vec![self.editor.read(cx).focus_handle(cx)]
        } else {
            self.focus_order(&presentation, cx)
        };
        let attachment_tray = self.attachment_tray(window, cx);
        let editor_focused = self.editor.read(cx).focus_handle(cx).is_focused(window);
        let motion = outline::motion(
            (
                status.glow,
                editor_focused,
                editor_focused && window.last_input_was_keyboard(),
            ),
            self.config.id_prefix,
            window,
            cx,
        );
        let composer = cx.entity().downgrade();
        let on_paste = move |item: &gpui::ClipboardItem, _: &mut Window, cx: &mut gpui::App| {
            let attachable = item.entries().iter().any(|entry| {
                matches!(
                    entry,
                    gpui::ClipboardEntry::Image(_) | gpui::ClipboardEntry::ExternalPaths(_)
                )
            });
            if attachable {
                composer
                    .update(cx, |_, cx| cx.emit(ComposerEvent::Paste(item.clone())))
                    .ok();
            }
            attachable
        };
        let pill = self
            .surface(
                editor_height,
                motion,
                voice_busy,
                attachment_tray,
                on_paste,
                cx,
            )
            // Status above the editor keeps both the editor and toolbar fixed as it changes.
            .when(!status.initial_history_pending, |pill| pill.child(toolbar));
        let open_folder = (!status.initial_history_pending)
            .then(|| self.open_folder_element(window, cx))
            .flatten();
        let composer = self.container(open_folder, pill);
        self.attach_focus_handlers(composer, focus_order, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attachment_alone_is_sendable_and_file_reading_disables_send() {
        let mut status = ComposerStatus {
            attachments: vec![std::sync::Arc::new(
                crate::runtime_data::PendingAttachment {
                    display_name: "notes.txt".to_owned(),
                    contents: crate::runtime_data::AttachmentContent::File(
                        b"notes".as_slice().into(),
                    ),
                },
            )],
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
