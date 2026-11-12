//! The global profile, its evidence and learning controls.

mod render;

use gpui::{Context, FocusHandle, Task, Window};
use hull_core::{EventId, UserProfileSnapshot};

use crate::runtime_data::{RuntimeProjectData, user_model::ProfileChange};

#[derive(Clone, Copy)]
enum Confirmation {
    Forget(EventId),
    Reset,
}

pub(crate) struct UserModelView {
    data: RuntimeProjectData,
    profile: Option<UserProfileSnapshot>,
    loading: bool,
    busy: bool,
    notice: Option<String>,
    confirmation: Option<Confirmation>,
    focus: FocusHandle,
    load_task: Option<Task<()>>,
    change_task: Option<Task<()>>,
}

impl UserModelView {
    pub(crate) fn new(
        data: RuntimeProjectData,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            data,
            profile: None,
            loading: false,
            busy: false,
            notice: None,
            confirmation: None,
            focus: cx.focus_handle().tab_stop(true),
            load_task: None,
            change_task: None,
        };
        view.reload(cx);
        view
    }

    pub(crate) fn set_target(
        &mut self,
        data: RuntimeProjectData,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.data.project() != data.project() {
            self.data = data;
            self.profile = None;
            self.confirmation = None;
            self.reload(cx);
        }
    }

    pub(crate) fn focus_scope(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
    }

    pub(crate) fn focus_tab_stop(
        &self,
        _backwards: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> bool {
        false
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
                    Ok(profile) => this.profile = Some(profile),
                    Err(_) => this.notice = Some("Could not load the profile. Try again.".into()),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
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
        self.change_task = Some(cx.spawn(async move |this, cx| {
            let result = data.change_user_profile(change).await;
            // The view may have closed while the mutation was running.
            this.update(cx, |this, cx| {
                this.busy = false;
                this.notice = result.err();
                this.reload(cx);
            })
            .ok();
        }));
        cx.notify();
    }
}
