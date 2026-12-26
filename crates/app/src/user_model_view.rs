mod render;
#[cfg(test)]
mod tests;

use crate::dialogs::WindowDialogExt as _;
use gpui::{AppContext as _, Context, FocusHandle, Task, Window};
use hull_core::{EventId, UserProfileSnapshot};
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

use crate::runtime_data::{
    RuntimeHostData,
    user_model::{ProfileChange, ProfileChangeError},
};

fn profile_change_error_copy(error: ProfileChangeError, change: ProfileChange) -> String {
    let forgotten = matches!(change, ProfileChange::Forget { .. });
    let update = matches!(change, ProfileChange::Rewrite);
    match error {
        ProfileChangeError::Closing => "Hull is closing.".to_owned(),
        ProfileChangeError::Runtime => "Couldn’t change the profile.".to_owned(),
        ProfileChangeError::RevisionConflict => {
            "The profile changed. Refresh and try again.".to_owned()
        }
        ProfileChangeError::RebuildRoute | ProfileChangeError::Rebuild if forgotten => {
            "Evidence forgotten; profile not updated.".to_owned()
        }
        ProfileChangeError::RebuildRoute | ProfileChangeError::Rebuild if update => {
            "Couldn’t update the profile.".to_owned()
        }
        ProfileChangeError::RebuildRoute | ProfileChangeError::Rebuild => {
            "Learning resumed; profile not updated.".to_owned()
        }
        ProfileChangeError::ExecutorStopped => "Hull stopped during the profile change.".to_owned(),
    }
}

#[derive(Clone, Copy)]
enum FocusAfterChange {
    Forget { evidence: EventId, index: usize },
    Reset,
}

/// The user wants to correct this learned point by telling Hull.
pub(crate) struct TellHull(pub(crate) String);

impl gpui::EventEmitter<TellHull> for UserModelView {}

pub(crate) struct UserModelView {
    data: RuntimeHostData,
    window_handle: gpui::AnyWindowHandle,
    profile: Option<UserProfileSnapshot>,
    loading: bool,
    busy: bool,
    notice: Option<String>,
    active: bool,
    /// Set when the page opens: an out-of-date profile is updated once, as soon as it has loaded.
    update_on_load: bool,
    dismissed: bool,
    failure: Rc<()>,
    confirmation: Option<Rc<u64>>,
    focus: FocusHandle,
    evidence_focus: HashMap<EventId, FocusHandle>,
    /// Per row: keeps a focused row, or its Forget, on screen.
    evidence_reveal: HashMap<EventId, (FocusHandle, std::rc::Rc<std::cell::Cell<bool>>)>,
    expanded_evidence: HashSet<EventId>,
    pub(crate) scroll: gpui::ScrollHandle,
    reset_was_focused: std::rc::Rc<std::cell::Cell<bool>>,
    confirm_focus: FocusHandle,
    cancel_focus: FocusHandle,
    reset_focus: FocusHandle,
    load_task: Option<Task<()>>,
    change_task: Option<Task<()>>,
    /// The automatic update, which leaves the page's controls usable.
    update_task: Option<Task<()>>,
    /// Why the last read failed. Kept apart from `notice` so a change's own outcome is not overwritten.
    reload_error: Option<Rc<str>>,
}

impl UserModelView {
    pub(crate) fn new(
        data: RuntimeHostData,
        window_handle: gpui::AnyWindowHandle,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            data,
            window_handle,
            profile: None,
            loading: false,
            busy: false,
            notice: None,
            active: false,
            update_on_load: false,
            dismissed: false,
            failure: Rc::new(()),
            confirmation: None,
            focus: cx.focus_handle().tab_stop(true),
            evidence_focus: HashMap::new(),
            evidence_reveal: HashMap::new(),
            expanded_evidence: HashSet::new(),
            scroll: gpui::ScrollHandle::new(),
            reset_was_focused: std::rc::Rc::default(),
            confirm_focus: cx.focus_handle().tab_stop(true),
            cancel_focus: cx.focus_handle().tab_stop(true),
            reset_focus: cx.focus_handle().tab_stop(true),
            load_task: None,
            change_task: None,
            update_task: None,
            reload_error: None,
        };
        view.reload(None, cx);
        view
    }

    pub(crate) fn set_data(&mut self, data: RuntimeHostData, cx: &mut Context<Self>) {
        if self.data.data_dir() != data.data_dir() {
            self.data = data;
            self.profile = None;
            self.notice = None;
            self.supersede_failure(cx);
            self.confirmation = None;
            self.reload(None, cx);
        }
    }

    fn supersede_failure(&mut self, cx: &mut Context<Self>) {
        self.dismissed = false;
        self.failure = Rc::new(());
        let failure = self.failure.clone();
        let view = cx.weak_entity();
        cx.defer(move |cx| {
            view.update(cx, |this, cx| {
                if Rc::ptr_eq(&this.failure, &failure) {
                    let id = cx.entity_id();
                    // The window may have closed before this deferred update.
                    this.window_handle
                        .update(cx, |_, window, cx| {
                            use crate::toast_stack::ToastWindowExt as _;
                            window.remove_toast1::<Self>(("profile", id), cx);
                        })
                        .ok();
                }
            })
            .ok();
        });
    }

    pub(crate) fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active == active {
            return;
        }
        self.active = active;
        self.failure = Rc::new(());
        if active && !self.busy {
            self.update_on_load = true;
            self.reload(None, cx);
        }
        let handle = self.window_handle;
        let view = cx.weak_entity();
        cx.defer(move |cx| {
            // The window may have closed before this deferred update.
            handle
                .update(cx, |_, window, cx| {
                    view.update(cx, |this, cx| {
                        if this.active != active {
                            return;
                        }
                        if active {
                            this.show_failure(window, cx);
                        } else {
                            use crate::toast_stack::ToastWindowExt as _;
                            window.remove_toast1::<Self>(("profile", cx.entity_id()), cx);
                        }
                    })
                    .ok();
                })
                .ok();
        });
    }

    fn show_failure(&self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::toast_stack::ToastWindowExt as _;
        let key = ("profile", cx.entity_id());
        window.remove_toast1::<Self>(key, cx);
        if !self.active || self.dismissed || self.loading {
            return;
        }
        let Some(message) = self.notice.as_deref().or(self.reload_error.as_deref()) else {
            return;
        };
        let failure = self.failure.clone();
        let view = cx.weak_entity();
        let mut toast = crate::toast_stack::Notice::error()
            .id1::<Self>(key)
            .message(message.to_owned())
            .with_dismiss("profile-toast-dismiss")
            .on_dismiss(move |_, cx| {
                view.update(cx, |view, cx| {
                    if Rc::ptr_eq(&view.failure, &failure) {
                        view.dismissed = true;
                        cx.notify();
                    }
                })
                .ok();
            });
        if let Some(reload_error) = self.reload_error.clone() {
            let view = cx.weak_entity();
            let failure = self.failure.clone();
            let label = if self.notice.is_some() {
                "Retry refresh"
            } else {
                "Retry"
            };
            toast = toast.action(move |_, _| {
                let view = view.clone();
                let rendered = reload_error.clone();
                let failure = failure.clone();
                crate::components::toast_retry("profile-toast-retry")
                    .label(label)
                    .on_click(move |_, window, cx| {
                        view.update(cx, |view, cx| {
                            if !view.dismissed {
                                view.retry_reload(&failure, &rendered, window, cx);
                            }
                        })
                        .ok();
                    })
            });
        }
        window.push_toast(toast, cx);
    }

    fn retry_reload(
        &mut self,
        failure: &Rc<()>,
        rendered: &Rc<str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::toast_stack::ToastWindowExt as _;
        if self.active
            && Rc::ptr_eq(&self.failure, failure)
            && !self.loading
            && !self.busy
            && self.confirmation.is_none()
            && self
                .reload_error
                .as_ref()
                .is_some_and(|live| Rc::ptr_eq(live, rendered))
        {
            window.remove_toast1::<Self>(("profile", cx.entity_id()), cx);
            self.reload(None, cx);
        }
    }

    pub(crate) fn focus_scope(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
    }

    pub(crate) fn contains_focus(&self, window: &Window, cx: &gpui::App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    fn reload(&mut self, focus_after: Option<FocusAfterChange>, cx: &mut Context<Self>) {
        let retrying = self.reload_error.is_some();
        #[cfg(feature = "offscreen-capture")]
        let (capture_first_read, capture_failed_refresh) = {
            let capture = !retrying
                && cx
                    .try_global::<crate::offscreen_capture::CaptureScenario>()
                    .is_some()
                && std::env::var("HULL_CAPTURE_LEARNED_REFRESH_FAILURE").as_deref() == Ok("1");
            (
                capture && self.profile.is_none(),
                capture && self.profile.is_some(),
            )
        };
        self.loading = true;
        let data = self.data.clone();
        let window_handle = self.window_handle;
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result = data.load_user_profile().await;
            #[cfg(feature = "offscreen-capture")]
            let result = if capture_failed_refresh {
                result.and(Err(crate::runtime_data::ProjectLoadError::Busy))
            } else {
                result
            };
            // The view or window may have closed while the Store read was running.
            cx.update_window(window_handle, |_, window, cx| {
                this.update(cx, |this, cx| {
                    this.loading = false;
                    match result {
                        Ok(profile) => {
                            this.evidence_focus.retain(|id, _| {
                                profile.evidence.iter().any(|evidence| evidence.id == *id)
                            });
                            this.evidence_reveal.retain(|id, _| {
                                profile.evidence.iter().any(|evidence| evidence.id == *id)
                            });
                            for evidence in &profile.evidence {
                                this.evidence_focus
                                    .entry(evidence.id)
                                    .or_insert_with(|| cx.focus_handle().tab_stop(true));
                                this.evidence_reveal
                                    .entry(evidence.id)
                                    .or_insert_with(|| (cx.focus_handle(), Default::default()));
                            }
                            if let Some(focus_after) = focus_after {
                                let evidence = match focus_after {
                                    FocusAfterChange::Forget { evidence, index } => profile
                                        .evidence
                                        .iter()
                                        .find(|item| item.id == evidence)
                                        .or_else(|| profile.evidence.get(index))
                                        .or_else(|| profile.evidence.last())
                                        .map(|item| item.id),
                                    FocusAfterChange::Reset => None,
                                };
                                cx.on_next_frame(window, move |this, window, cx| {
                                    if window.focused(cx).is_some()
                                        && !this.confirm_focus.is_focused(window)
                                        && !this.focus.is_focused(window)
                                    {
                                        return;
                                    }
                                    if let Some(focus) =
                                        evidence.and_then(|id| this.evidence_focus.get(&id))
                                    {
                                        focus.focus(window, cx);
                                    } else {
                                        this.focus.focus(window, cx);
                                        window.focus_next(cx);
                                    }
                                });
                            }
                            this.reload_error = None;
                            if retrying {
                                this.notice = None;
                            }
                            let stale = profile.learning_enabled
                                && profile.rewrite_required
                                && !profile.evidence.is_empty();
                            this.profile = Some(profile);
                            if std::mem::take(&mut this.update_on_load)
                                && stale
                                && this.active
                                && !this.busy
                            {
                                this.update_profile(cx);
                            }
                            #[cfg(feature = "offscreen-capture")]
                            if capture_first_read {
                                cx.on_next_frame(window, |this, _, cx| this.reload(None, cx));
                            }
                        }
                        Err(_) => {
                            this.reload_error = Some(if this.profile.is_some() {
                                "Couldn’t refresh profile.".into()
                            } else {
                                "Couldn’t load the profile.".into()
                            });
                        }
                    }
                    this.failure = Rc::new(());
                    this.dismissed = false;
                    this.show_failure(window, cx);
                    cx.notify();
                })
            })
            .ok();
        }));
        cx.notify();
    }

    /// Brings an out-of-date profile up to date without locking the page.
    fn update_profile(&mut self, cx: &mut Context<Self>) {
        let data = self.data.clone();
        self.update_task = Some(cx.spawn(async move |this, cx| {
            let result = data.change_user_profile(ProfileChange::Rewrite).await;
            // The view may have closed while the provider was answering.
            this.update(cx, |this, cx| {
                // A change in flight reports and reloads when it finishes.
                if this.busy {
                    return;
                }
                if let Err(error) = result {
                    this.notice = Some(profile_change_error_copy(error, ProfileChange::Rewrite));
                }
                this.reload(None, cx);
            })
            .ok();
        }));
    }

    fn forget(&mut self, evidence: EventId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(profile) = &self.profile {
            let revision = profile.revision;
            self.focus.focus(window, cx);
            self.change(ProfileChange::Forget { revision, evidence }, cx);
        }
    }

    fn begin_confirmation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use gpui_component::WindowExt as _;
        if self.confirmation.is_some() || self.busy {
            return;
        }
        let Some(revision) = self.profile.as_ref().map(|profile| profile.revision) else {
            return;
        };
        let confirmation = Rc::new(revision);
        self.confirmation = Some(confirmation.clone());
        let focus_confirmation = confirmation.clone();
        let view = cx.weak_entity();
        let cancel_focus = self.cancel_focus.clone();
        let confirm_focus = self.confirm_focus.clone();
        window.open_owned_dialog(cx, move |dialog, window, app| {
            use gpui::ParentElement as _;

            let cancel_view = view.clone();
            let escape_view = view.clone();
            let confirm_view = view.clone();
            let close_view = view.clone();
            let keyboard_view = view.clone();
            let keyboard_confirm = confirm_focus.clone();
            let keyboard_confirmation = confirmation.clone();
            let cancel_confirmation = confirmation.clone();
            let escape_confirmation = confirmation.clone();
            let close_confirmation = confirmation.clone();
            let confirm_confirmation = confirmation.clone();
            dialog
                .title("Reset profile?")
                .child("This removes the profile and all evidence.")
                .width(gpui::px(crate::components::DIALOG_WIDTH))
                .close_button(false)
                .overlay_closable(false)
                .on_ok(move |_, window, app| {
                    keyboard_view
                        .update(app, |view, cx| {
                            if !view
                                .confirmation
                                .as_ref()
                                .is_some_and(|current| Rc::ptr_eq(current, &keyboard_confirmation))
                            {
                                return false;
                            }
                            if keyboard_confirm.is_focused(window) {
                                view.confirm(&keyboard_confirmation, cx)
                            } else {
                                view.cancel_confirmation(window, cx);
                                true
                            }
                        })
                        .unwrap_or(false)
                })
                .on_cancel(move |_, _, app| {
                    escape_view
                        .read_with(app, |view, _| {
                            view.confirmation
                                .as_ref()
                                .is_some_and(|current| Rc::ptr_eq(current, &escape_confirmation))
                        })
                        .unwrap_or(false)
                })
                .on_close(move |_, window, app| {
                    close_view
                        .update(app, |view, cx| {
                            if view
                                .confirmation
                                .as_ref()
                                .is_some_and(|current| Rc::ptr_eq(current, &close_confirmation))
                            {
                                view.cancel_confirmation(window, cx);
                            }
                        })
                        .ok();
                })
                .footer(
                    crate::components::dialog_footer(app)
                        .child(crate::theme::focus_ring(
                            crate::components::action_button(
                                "profile-cancel",
                                crate::components::ActionVariant::Default,
                                crate::components::ActionSize::Default,
                            )
                            .label("Cancel")
                            .tab_stop(false)
                            .on_click(move |_, window, app| {
                                let accepted = cancel_view
                                    .update(app, |view, cx| {
                                        if view.confirmation.as_ref().is_some_and(|current| {
                                            Rc::ptr_eq(current, &cancel_confirmation)
                                        }) {
                                            view.cancel_confirmation(window, cx);
                                            true
                                        } else {
                                            false
                                        }
                                    })
                                    .unwrap_or(false);
                                if accepted {
                                    window.close_dialog(app);
                                }
                            }),
                            &cancel_focus,
                            window,
                            app,
                        ))
                        .child(crate::theme::focus_ring(
                            crate::components::action_button(
                                "profile-confirm",
                                crate::components::ActionVariant::Destructive,
                                crate::components::ActionSize::Default,
                            )
                            .label("Reset profile")
                            .tab_stop(false)
                            .on_click(move |_, window, app| {
                                let accepted = confirm_view
                                    .update(app, |view, cx| view.confirm(&confirm_confirmation, cx))
                                    .unwrap_or(false);
                                if accepted {
                                    window.close_dialog(app);
                                }
                            }),
                            &confirm_focus,
                            window,
                            app,
                        )),
                )
        });
        let dialog_focus = window.focused(cx);
        cx.on_next_frame(window, move |this, window, cx| {
            if this
                .confirmation
                .as_ref()
                .is_some_and(|current| Rc::ptr_eq(current, &focus_confirmation))
                && dialog_focus.is_some()
                && window.focused(cx) == dialog_focus
            {
                this.cancel_focus.focus(window, cx);
            }
        });
    }

    fn cancel_confirmation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirmation = None;
        let owns_focus = self.cancel_focus.contains_focused(window, cx)
            || self.confirm_focus.contains_focused(window, cx)
            || self.reset_focus.is_focused(window);
        if let Some(focused) = window.focused(cx).filter(|_| owns_focus) {
            cx.on_next_frame(window, move |this, window, cx| {
                if this.confirmation.is_none() && window.focused(cx).as_ref() == Some(&focused) {
                    this.reset_focus.focus(window, cx);
                }
            });
        }
        cx.notify();
    }

    fn confirm(&mut self, confirmation: &Rc<u64>, cx: &mut Context<Self>) -> bool {
        if self.busy
            || !self
                .confirmation
                .as_ref()
                .is_some_and(|current| Rc::ptr_eq(current, confirmation))
        {
            return false;
        }
        self.change(
            ProfileChange::Reset {
                revision: **confirmation,
            },
            cx,
        );
        true
    }

    fn change(&mut self, change: ProfileChange, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let focus_after = match (&change, self.profile.as_ref()) {
            (ProfileChange::Forget { evidence, .. }, Some(profile)) => profile
                .evidence
                .iter()
                .position(|item| item.id == *evidence)
                .map(|index| FocusAfterChange::Forget {
                    evidence: *evidence,
                    index,
                }),
            (ProfileChange::Reset { .. }, _) => Some(FocusAfterChange::Reset),
            _ => None,
        };
        if matches!(
            &change,
            ProfileChange::Forget { .. } | ProfileChange::Reset { .. }
        ) {
            self.load_task = None;
            self.profile = None;
        }
        self.busy = true;
        self.notice = None;
        self.reload_error = None;
        self.supersede_failure(cx);
        self.confirmation = None;
        let data = self.data.clone();
        self.change_task = Some(cx.spawn(async move |this, cx| {
            let result = data.change_user_profile(change).await;
            // The view may have closed while the mutation was running.
            this.update(cx, |this, cx| {
                this.busy = false;
                if let Err(error) = result {
                    this.notice = Some(profile_change_error_copy(error, change));
                }
                this.reload(focus_after, cx);
            })
            .ok();
        }));
        cx.notify();
    }
}
