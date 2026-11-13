//! The global profile, its evidence and learning controls.

mod render;
#[cfg(test)]
mod tests;

use gpui::{Context, FocusHandle, Task, Window};
use hull_core::{EventId, UserProfileSnapshot};
use std::collections::HashMap;

use crate::runtime_data::{
    RuntimeHostData,
    user_model::{ProfileChange, ProfileChangeError},
};

fn profile_change_error_copy(error: ProfileChangeError, forgotten: bool) -> String {
    match error {
        ProfileChangeError::Closing => "Hull is closing. Reopen it to retry.".to_owned(),
        ProfileChangeError::Runtime(error) => error.to_string(),
        ProfileChangeError::RebuildRoute(_) if forgotten => {
            "Evidence forgotten. Connect a provider or check provider settings, then update the profile.".to_owned()
        }
        ProfileChangeError::Rebuild(_) if forgotten => {
            "Evidence forgotten. The profile could not be updated. Check it before trying Update now.".to_owned()
        }
        ProfileChangeError::RebuildRoute(error) => {
            format!("Profile saved, but it could not be rebuilt: {error}")
        }
        ProfileChangeError::Rebuild(error) => format!("Profile saved; rebuild failed: {error}"),
        ProfileChangeError::ExecutorStopped => {
            "Hull stopped before the profile change finished.".to_owned()
        }
    }
}

#[derive(Clone, Copy)]
enum Confirmation {
    Forget(EventId),
    Reset,
}

pub(crate) struct UserModelView {
    data: RuntimeHostData,
    profile: Option<UserProfileSnapshot>,
    loading: bool,
    busy: bool,
    notice: Option<String>,
    confirmation: Option<Confirmation>,
    focus: FocusHandle,
    evidence_focus: HashMap<EventId, FocusHandle>,
    confirm_focus: FocusHandle,
    cancel_focus: FocusHandle,
    reset_focus: FocusHandle,
    load_task: Option<Task<()>>,
    change_task: Option<Task<()>>,
}

impl UserModelView {
    pub(crate) fn new(data: RuntimeHostData, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            data,
            profile: None,
            loading: false,
            busy: false,
            notice: None,
            confirmation: None,
            focus: cx.focus_handle().tab_stop(true),
            evidence_focus: HashMap::new(),
            confirm_focus: cx.focus_handle().tab_stop(true),
            cancel_focus: cx.focus_handle().tab_stop(true),
            reset_focus: cx.focus_handle().tab_stop(true),
            load_task: None,
            change_task: None,
        };
        view.reload(cx);
        view
    }

    pub(crate) fn set_data(&mut self, data: RuntimeHostData, cx: &mut Context<Self>) {
        if self.data.data_dir() != data.data_dir() {
            self.data = data;
            self.profile = None;
            self.confirmation = None;
            self.reload(cx);
        }
    }

    pub(crate) fn focus_scope(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
    }

    pub(crate) fn contains_focus(&self, window: &Window, cx: &gpui::App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        let data = self.data.clone();
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result = data.load_user_profile().await;
            // The view may have closed while the Store read was running.
            this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(profile) => {
                        this.evidence_focus.retain(|id, _| {
                            profile.evidence.iter().any(|evidence| evidence.id == *id)
                        });
                        for evidence in &profile.evidence {
                            this.evidence_focus
                                .entry(evidence.id)
                                .or_insert_with(|| cx.focus_handle().tab_stop(true));
                        }
                        this.profile = Some(profile);
                    }
                    Err(_) => this.notice = Some("Could not load the profile. Try again.".into()),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    pub(crate) fn move_evidence_focus(
        &self,
        backwards: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(profile) = &self.profile else {
            return false;
        };
        let mut order = Vec::new();
        for evidence in &profile.evidence {
            if matches!(self.confirmation, Some(Confirmation::Forget(id)) if id == evidence.id) {
                order.push(self.confirm_focus.clone());
                order.push(self.cancel_focus.clone());
            } else if let Some(focus) = self.evidence_focus.get(&evidence.id) {
                order.push(focus.clone());
            }
        }
        if matches!(self.confirmation, Some(Confirmation::Reset)) {
            order.push(self.confirm_focus.clone());
            order.push(self.cancel_focus.clone());
        }
        let Some(index) = order.iter().position(|focus| focus.is_focused(window)) else {
            return false;
        };
        let next = if backwards {
            index.checked_sub(1)
        } else {
            index.checked_add(1).filter(|next| *next < order.len())
        };
        if let Some(focus) = next.and_then(|index| order.get(index)) {
            focus.focus(window, cx);
        } else if backwards {
            window.focus_prev(cx);
        } else {
            window.focus_next(cx);
        }
        true
    }

    fn begin_confirmation(
        &mut self,
        confirmation: Confirmation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.confirmation = Some(confirmation);
        cx.on_next_frame(window, |this, window, cx| {
            this.confirm_focus.focus(window, cx)
        });
        cx.notify();
    }

    fn cancel_confirmation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let previous = self.confirmation.take();
        match previous {
            Some(Confirmation::Forget(id)) => {
                cx.on_next_frame(window, move |this, window, cx| {
                    if let Some(focus) = this.evidence_focus.get(&id) {
                        focus.focus(window, cx);
                    }
                });
            }
            Some(Confirmation::Reset) => {
                cx.on_next_frame(window, |this, window, cx| {
                    this.reset_focus.focus(window, cx)
                });
            }
            None => {}
        }
        cx.notify();
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        let (Some(confirmation), Some(profile)) = (self.confirmation, self.profile.as_ref()) else {
            return;
        };
        let revision = profile.revision;
        self.change(
            match confirmation {
                Confirmation::Forget(evidence) => ProfileChange::Forget { revision, evidence },
                Confirmation::Reset => ProfileChange::Reset { revision },
            },
            cx,
        );
    }

    fn change(&mut self, change: ProfileChange, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if matches!(
            &change,
            ProfileChange::Forget { .. } | ProfileChange::Reset { .. }
        ) {
            self.load_task = None;
            self.profile = None;
        }
        self.busy = true;
        self.notice = None;
        self.confirmation = None;
        let data = self.data.clone();
        let forgotten = matches!(change, ProfileChange::Forget { .. });
        self.change_task = Some(cx.spawn(async move |this, cx| {
            let result = data.change_user_profile(change).await;
            // The view may have closed while the mutation was running.
            this.update(cx, |this, cx| {
                this.busy = false;
                this.notice = result
                    .err()
                    .map(|error| profile_change_error_copy(error, forgotten));
                this.reload(cx);
            })
            .ok();
        }));
        cx.notify();
    }
}
