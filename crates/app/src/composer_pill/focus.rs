use super::*;
use crate::voice_controls::VoiceControlState;
use gpui_component::input::{IndentInline, OutdentInline};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ModelFocusTarget {
    Picker,
    ProviderSettings,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum UnavailablePickerPolicy {
    PreferProviderSettings,
    KeepPicker,
}

pub(super) fn model_focus_target(
    state: ModelChipState,
    has_model_menu: bool,
    has_provider_settings: bool,
    unavailable_picker_policy: UnavailablePickerPolicy,
) -> Option<ModelFocusTarget> {
    if state == ModelChipState::Unavailable {
        if has_model_menu
            && (unavailable_picker_policy == UnavailablePickerPolicy::KeepPicker
                || !has_provider_settings)
        {
            Some(ModelFocusTarget::Picker)
        } else {
            has_provider_settings.then_some(ModelFocusTarget::ProviderSettings)
        }
    } else if matches!(state, ModelChipState::Ready | ModelChipState::Quiet) && has_model_menu {
        Some(ModelFocusTarget::Picker)
    } else {
        None
    }
}

fn move_composer_focus(
    order: &[FocusHandle],
    traps_focus: bool,
    backwards: bool,
    window: &mut Window,
    cx: &mut App,
) {
    if let Some(current) = order.iter().position(|focus| focus.is_focused(window)) {
        if traps_focus {
            let next = if backwards {
                if current == 0 {
                    order.len() - 1
                } else {
                    current - 1
                }
            } else {
                (current + 1) % order.len()
            };
            order[next].focus(window, cx);
        } else if backwards && current > 0 {
            order[current - 1].focus(window, cx);
        } else if !backwards && current + 1 < order.len() {
            order[current + 1].focus(window, cx);
        } else if backwards {
            window.focus_prev(cx);
        } else {
            window.focus_next(cx);
        }
    } else if backwards {
        window.focus_prev(cx);
    } else {
        window.focus_next(cx);
    }
}

impl Composer {
    pub(super) fn unavailable_picker_policy(&self) -> UnavailablePickerPolicy {
        if self.status.model_chip_state == ModelChipState::Unavailable
            && self.status.recovery_notice.as_ref().is_some_and(|notice| {
                notice
                    .actions
                    .iter()
                    .any(|label| label.starts_with("Connect "))
            })
        {
            UnavailablePickerPolicy::KeepPicker
        } else {
            UnavailablePickerPolicy::PreferProviderSettings
        }
    }

    pub(super) fn model_focus_target(&self) -> Option<ModelFocusTarget> {
        model_focus_target(
            self.status.model_chip_state,
            self.config.show_model_chip,
            self.config.provider_sign_in,
            self.unavailable_picker_policy(),
        )
    }

    pub(super) fn focus_order(
        &self,
        presentation: &ComposerPillPresentation,
        examples_visible: bool,
        examples_interactive: bool,
        cx: &App,
    ) -> Vec<FocusHandle> {
        let (config, status, handles) = (&self.config, &self.status, &self.focus);
        let mut order = Vec::new();
        if config.title.is_some() {
            order.push(handles.close.clone());
        }
        if status
            .recovery_notice
            .as_ref()
            .is_some_and(|notice| !notice.busy)
        {
            order.extend(handles.recovery_actions.iter().cloned());
        }
        if status.show_open_folder {
            order.push(handles.open_folder.clone());
        }
        order.push(self.editor.read(cx).focus_handle(cx));
        if status.project.is_some() {
            order.push(handles.project.clone());
        }
        if status.seat.is_some() {
            order.push(handles.seat.clone());
        }
        if config.reserve_model_status_line
            && status.model_chip_state == ModelChipState::Unavailable
        {
            order.push(handles.model.clone());
            if !status.model_status_quiet && config.provider_sign_in {
                order.push(handles.provider_settings.clone());
            }
        } else {
            match self.model_focus_target() {
                Some(ModelFocusTarget::Picker) => order.push(handles.model.clone()),
                Some(ModelFocusTarget::ProviderSettings) => {
                    order.push(handles.provider_settings.clone());
                }
                None => {}
            }
        }
        if config.show_routine {
            order.push(handles.routine.clone());
        }
        if config.show_schedule {
            order.push(handles.schedule.clone());
        }
        match self.voice_state(cx) {
            VoiceControlState::Hidden => {}
            VoiceControlState::Ready => {
                if !self
                    .dictation
                    .as_ref()
                    .is_some_and(|d| d.read(cx).model_missing())
                {
                    order.push(handles.voice.clone());
                }
            }
            VoiceControlState::Starting | VoiceControlState::Transcribing => {
                order.push(handles.voice_cancel.clone());
            }
            VoiceControlState::Recording => {
                order.push(handles.voice_cancel.clone());
                order.push(handles.voice_stop.clone());
            }
            VoiceControlState::Draft | VoiceControlState::DraftEdited => {
                order.push(handles.voice_discard.clone());
            }
        }
        if status.context_usage.is_some() {
            order.push(handles.context_usage.clone());
        }
        if !presentation.send_disabled {
            order.push(handles.send.clone());
        }
        if examples_visible && examples_interactive {
            order.extend(
                handles
                    .examples
                    .iter()
                    .take(NEW_WORK_EXAMPLES.len())
                    .cloned(),
            );
        }
        order
    }

    pub(super) fn attach_focus_handlers(
        &self,
        composer: gpui::Stateful<gpui::Div>,
        focus_order: Vec<FocusHandle>,
        cx: &Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let traps_focus = self.config.focus_mode == ComposerFocusMode::Modal;
        let focus_order = Rc::new(focus_order);
        let forward_order = focus_order.clone();
        let reverse_order = focus_order.clone();
        let (keys, release) = (self.dictation.clone(), self.dictation.clone());
        let stop_on_escape = self.is_new_work();
        let folder_focus = self.focus.open_folder.clone();
        let recovery_focus = self.focus.recovery_actions.first().cloned();
        let weak = cx.weak_entity();
        composer
            .capture_action(move |_: &IndentInline, window, cx| {
                window.prevent_default();
                move_composer_focus(&forward_order, traps_focus, false, window, cx);
                cx.stop_propagation();
            })
            .capture_action(move |_: &OutdentInline, window, cx| {
                window.prevent_default();
                move_composer_focus(&reverse_order, traps_focus, true, window, cx);
                cx.stop_propagation();
            })
            .capture_key_down(move |event, window, cx| {
                if !event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    let folder = folder_focus.is_focused(window);
                    let recovery = recovery_focus
                        .as_ref()
                        .is_some_and(|focus| focus.is_focused(window));
                    if folder || recovery {
                        window.prevent_default();
                        cx.stop_propagation();
                        // The composer may have closed before the key was delivered.
                        weak.update(cx, |this, cx| {
                            if folder && this.status.show_open_folder {
                                cx.emit(ComposerEvent::OpenFolder);
                            } else if recovery && let Some(notice) = &this.status.recovery_notice {
                                if !notice.busy && notice.actions.len() == 1 {
                                    cx.emit(ComposerEvent::RecoveryAction(0));
                                } else if !notice.busy && notice.actions.len() > 1 {
                                    this.recovery_menu_open = !this.recovery_menu_open;
                                    cx.notify();
                                }
                            }
                        })
                        .ok();
                        return;
                    }
                }
                if let Some(dictation) = &keys
                    && dictation.update(cx, |dictation, cx| {
                        dictation.key_down(event, stop_on_escape, cx)
                    })
                {
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key.eq_ignore_ascii_case("tab") {
                    window.prevent_default();
                    move_composer_focus(
                        &focus_order,
                        traps_focus,
                        event.keystroke.modifiers.shift,
                        window,
                        cx,
                    );
                    cx.stop_propagation();
                }
            })
            .on_key_up(move |event, window, cx| {
                if let Some(dictation) = &release
                    && dictation.update(cx, |dictation, cx| dictation.key_up(event, cx))
                {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            })
    }
}
