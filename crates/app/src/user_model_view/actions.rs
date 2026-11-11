//! Scope, learning controls, and model update actions for the user-model view.

use super::interaction::{
    UpdateKeyAction, UpdateReadiness, UserModelActivity, correction_key_chord,
    model_controls_enabled, model_update_state_reason, update_disabled_reason, update_key_action,
};
use super::{UserModelView, user_model_update_error_capture_fixture};
use crate::runtime_data::ProjectSelection;
use gpui::{Context, Window};
use hull_core::{CommandId, LearningControls, ModelScope};

impl UserModelView {
    pub(super) fn toggle_scope(&mut self, cx: &mut Context<Self>) {
        if self.activity.is_busy() {
            return;
        }
        self.scope = match self.scope {
            ModelScope::Project(_) => ModelScope::OwnerGlobal,
            ModelScope::OwnerGlobal => ModelScope::Project(self.data.project()),
        };
        self.selection = ProjectSelection::new(self.data.project(), CommandId::new());
        self.bundle = None;
        self.expanded = None;
        self.expanded_belief = None;
        self.show_all_evidence = None;
        self.selected_belief = None;
        self.correcting = None;
        self.activity = UserModelActivity::Idle;
        self.reload(cx);
    }

    pub(super) fn toggle_control(&mut self, learning: bool, cx: &mut Context<Self>) {
        let Some(bundle) = &self.bundle else {
            return;
        };
        if !model_controls_enabled(
            self.bundle.is_some(),
            self.loading,
            self.failed,
            self.activity,
        ) {
            return;
        }
        let snapshot = &bundle.snapshot;
        let controls = snapshot.controls;
        let next = if learning {
            LearningControls::new(!controls.learn_enabled(), controls.use_enabled())
        } else {
            LearningControls::new(controls.learn_enabled(), !controls.use_enabled())
        };
        let data = self.data.clone();
        let model = snapshot.model;
        let scope = self.scope.clone();
        let selection = self.selection;
        let state = snapshot.state_revision;
        self.activity = UserModelActivity::Mutating;
        cx.spawn(async move |this, cx| {
            let outcome = data
                .set_user_model_controls(model, scope, state, next)
                .await;
            // The view or window may already be closed.
            this.update(cx, |this, cx| {
                if this.selection != selection {
                    return;
                }
                this.activity = UserModelActivity::Idle;
                if outcome.is_err() {
                    this.notice_is_error = false;
                    this.notice = Some("Changed elsewhere. Showing the latest.".into());
                }
                this.reload(cx);
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn can_update_user_model(&self) -> bool {
        if !model_controls_enabled(
            self.bundle.is_some(),
            self.loading,
            self.failed,
            self.activity,
        ) || !matches!(self.scope, ModelScope::Project(_))
        {
            return false;
        }
        let Some(snapshot) = self.bundle.as_ref().map(|bundle| &bundle.snapshot) else {
            return false;
        };
        if !user_model_update_error_capture_fixture()
            && self
                .data
                .default_route_presentation()
                .disabled_reason
                .is_some()
        {
            return false;
        }
        snapshot.controls.learn_enabled() && snapshot.controls.use_enabled()
    }

    pub(super) fn update_reason(&self) -> Option<&'static str> {
        if let Some(reason) =
            model_update_state_reason(self.bundle.is_some(), self.loading, self.failed)
        {
            return Some(reason);
        }
        let has_route = user_model_update_error_capture_fixture()
            || self
                .data
                .default_route_presentation()
                .disabled_reason
                .is_none();
        let Some(snapshot) = self.bundle.as_ref().map(|bundle| &bundle.snapshot) else {
            return update_disabled_reason(
                self.activity,
                &self.scope,
                false,
                false,
                UpdateReadiness::Loading,
            );
        };
        update_disabled_reason(
            self.activity,
            &self.scope,
            snapshot.controls.learn_enabled(),
            snapshot.controls.use_enabled(),
            if has_route {
                UpdateReadiness::Ready
            } else {
                UpdateReadiness::MissingRoute
            },
        )
    }

    pub(super) fn handle_update_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if update_key_action(
            event.keystroke.key.as_str(),
            event.is_held,
            correction_key_chord(event),
            !self.can_update_user_model(),
        ) == UpdateKeyAction::Activate
        {
            window.prevent_default();
            cx.stop_propagation();
            self.update_user_model(cx);
        }
    }

    pub(super) fn update_user_model(&mut self, cx: &mut Context<Self>) {
        if !self.can_update_user_model() {
            return;
        }
        let Some(snapshot) = self.bundle.as_ref().map(|bundle| &bundle.snapshot) else {
            return;
        };
        let model = snapshot.model;
        let expected_state = snapshot.state_revision;
        let scope = self.scope.clone();
        let selection = self.selection;
        let data = self.data.clone();
        self.activity = UserModelActivity::Updating;
        self.notice = None;
        self.notice_is_error = false;
        cx.notify();
        if user_model_update_error_capture_fixture() {
            self.activity = UserModelActivity::Idle;
            self.notice_is_error = true;
            self.notice = Some(
                "The rebuild task could not finish. Check the project, then try Update now again."
                    .to_owned(),
            );
            cx.notify();
            return;
        }
        cx.spawn(async move |this, cx| {
            let outcome = data.update_user_model(model, scope, expected_state).await;
            // The view or window may already be closed.
            this.update(cx, |this, cx| {
                if this.selection != selection {
                    return;
                }
                this.activity = UserModelActivity::Idle;
                this.notice_is_error = outcome.result.is_err();
                this.notice = Some(match outcome.result {
                    Ok(_) => "Updated. Hull will use this from now on.".to_owned(),
                    Err(error) if outcome.task.is_some() => {
                        format!("The rebuild task could not finish. {error} Check the project, then try Update now again.")
                    }
                    Err(error) if error.contains("Check that the project is available") => error,
                    Err(error) => format!("{error} Check the project, then try Update now again."),
                });
                this.reload(cx);
            }).ok();
        })
        .detach();
    }
}
