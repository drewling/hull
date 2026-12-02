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

fn move_composer_focus(order: &[FocusHandle], backwards: bool, window: &mut Window, cx: &mut App) {
    if let Some(current) = order.iter().position(|focus| focus.is_focused(window)) {
        let next = if backwards {
            current.checked_sub(1)
        } else {
            current.checked_add(1)
        };
        if let Some(focus) = next.and_then(|index| order.get(index)) {
            focus.focus(window, cx);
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

fn dismiss_focused_model_menu(menu: &ModelMenuState, window: &mut Window, cx: &mut App) -> bool {
    let menu = menu.borrow().clone();
    if let Some(menu) = menu.filter(|menu| menu.focus_handle(cx).contains_focused(window, cx)) {
        menu.update(cx, |_, cx| cx.emit(gpui::DismissEvent));
        true
    } else {
        false
    }
}

impl Composer {
    pub(crate) fn focus_attachment_button(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.attach_file.focus(window, cx);
    }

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
        cx: &App,
    ) -> Vec<FocusHandle> {
        let (config, status, handles) = (&self.config, &self.status, &self.focus);
        if status.host_unavailable {
            return Vec::new();
        }
        let mut order = vec![self.editor.read(cx).focus_handle(cx)];
        if status.attachment_name.is_some() && !status.attachment_busy && !status.sending {
            order.push(handles.remove_attachment.clone());
        }
        if !status.attachment_busy && !status.sending {
            order.push(handles.attach_file.clone());
            if let Some(focus) = &handles.attachment_recovery {
                order.push(focus.clone());
            }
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
        if status.effort.is_some() && !status.effort_saving && !status.sending {
            order.push(handles.effort.clone());
            if let Some(focus) = &handles.effort_recovery {
                order.push(focus.clone());
            }
        }
        if config.show_routine {
            order.push(handles.routine.clone());
        }
        match self.voice_state(cx) {
            VoiceControlState::Hidden => {}
            // Also reachable with no model: the button then opens Settings > Voice.
            VoiceControlState::Ready
            | VoiceControlState::Starting
            | VoiceControlState::Recording
            | VoiceControlState::Transcribing => order.push(handles.voice.clone()),
            VoiceControlState::Draft | VoiceControlState::DraftEdited => {
                order.push(handles.voice_discard.clone());
            }
        }
        if status.context_usage.is_some_and(|state| {
            super::status::context_usage_presentation(state)
                .percent
                .is_some()
        }) {
            order.push(handles.context_usage.clone());
        }
        if status
            .recovery_notice
            .as_ref()
            .is_some_and(|notice| notice.inline && !notice.busy)
        {
            order.extend(handles.recovery_actions.iter().cloned());
        }
        if !presentation.send_disabled {
            order.push(handles.send.clone());
        }
        if status.show_open_folder {
            order.push(handles.open_folder.clone());
        }
        order
    }

    pub(super) fn attach_focus_handlers(
        &self,
        composer: gpui::Stateful<gpui::Div>,
        focus_order: Vec<FocusHandle>,
        cx: &Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let focus_order = Rc::new(focus_order);
        let forward_order = focus_order.clone();
        let reverse_order = focus_order.clone();
        let (keys, release, modifiers) = (
            self.dictation.clone(),
            self.dictation.clone(),
            self.dictation.clone(),
        );
        let folder_focus = self.focus.open_folder.clone();
        let attachment_focus = self.focus.attachment_recovery.clone();
        let attachment_identity = self.status.attachment_recovery.clone();
        let effort_focus = self.focus.effort_recovery.clone();
        let effort_identity = self.status.effort_recovery.clone();
        let recovery_focus = self.focus.recovery_actions.first().cloned();
        let recovery_identity = self
            .status
            .recovery_notice
            .as_ref()
            .filter(|notice| !notice.busy && notice.actions.len() == 1)
            .map(|notice| notice.identity.clone());
        let weak = cx.weak_entity();
        let model_menu = self.status.model_menu.clone();
        let forward_menu = model_menu.clone();
        let reverse_menu = model_menu.clone();
        composer
            .capture_action(move |_: &IndentInline, window, cx| {
                window.prevent_default();
                if !dismiss_focused_model_menu(&forward_menu, window, cx) {
                    move_composer_focus(&forward_order, false, window, cx);
                }
                cx.stop_propagation();
            })
            .capture_action(move |_: &OutdentInline, window, cx| {
                window.prevent_default();
                if !dismiss_focused_model_menu(&reverse_menu, window, cx) {
                    move_composer_focus(&reverse_order, true, window, cx);
                }
                cx.stop_propagation();
            })
            .capture_key_down(move |event, window, cx| {
                if !event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    let folder = folder_focus.is_focused(window);
                    let recovery = recovery_focus
                        .as_ref()
                        .is_some_and(|focus| focus.is_focused(window));
                    let attachment = attachment_focus
                        .as_ref()
                        .is_some_and(|focus| focus.is_focused(window));
                    let effort = effort_focus
                        .as_ref()
                        .is_some_and(|focus| focus.is_focused(window));
                    if folder || recovery || attachment || effort {
                        window.prevent_default();
                        cx.stop_propagation();
                        // The composer may have closed before the key was delivered.
                        weak.update(cx, |this, cx| {
                            if folder && this.status.show_open_folder {
                                cx.emit(ComposerEvent::OpenFolder);
                            } else if recovery && let Some(identity) = &recovery_identity {
                                cx.emit(ComposerEvent::RecoveryAction(0, identity.clone()));
                            } else if attachment && let Some(identity) = &attachment_identity {
                                cx.emit(ComposerEvent::RetryAttachment(identity.clone()));
                            } else if effort && let Some(identity) = &effort_identity {
                                cx.emit(ComposerEvent::RetryEffort(identity.clone()));
                            }
                        })
                        .ok();
                        return;
                    }
                }
                if let Some(dictation) = &keys
                    && dictation.update(cx, |dictation, cx| dictation.key_down(event, window, cx))
                {
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key.eq_ignore_ascii_case("tab") {
                    if !dismiss_focused_model_menu(&model_menu, window, cx) {
                        move_composer_focus(
                            &focus_order,
                            event.keystroke.modifiers.shift,
                            window,
                            cx,
                        );
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                }
            })
            .on_modifiers_changed(move |event, _, cx| {
                if let Some(dictation) = &modifiers {
                    dictation.update(cx, |dictation, cx| {
                        dictation.modifiers_changed(event.modifiers, cx)
                    });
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
