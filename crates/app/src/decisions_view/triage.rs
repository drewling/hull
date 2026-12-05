//! Ask Hull to review a question again.
#[cfg(test)]
mod host_tests;
#[cfg(test)]
mod tests;
use super::{CommandId, Context, DecisionId, DecisionsView};
use crate::components::{ActionSize, ActionVariant, action_button};
use crate::{
    runtime_data::ProjectLoadError,
    theme::{ActiveHullTheme as _, META_SIZE, spacing},
};
use gpui::{div, prelude::*, px};
use gpui_component::{Disableable, ElementExt as _};
use hull_core::{
    Actor, AwayTriage, AwayTriageExpectation, AwayTriageRetry, DecisionRevision, MessageId,
};

const TRIAGE_ERROR: &str = "Couldn’t ask Hull.";
const TRIAGE_WARNING: &str = "An earlier attempt may still be running or may already have acted.";

impl DecisionsView {
    pub(super) fn render_triage_retry(
        &self,
        window: &gpui::Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        use crate::toast_stack::ToastWindowExt as _;
        let snapshot = self.state.selected()?;
        let toast_visible = self
            .triage_retry_error
            .is_some_and(|(decision, _)| decision == snapshot.request.id)
            && window.has_toast1::<DecisionsView>(TRIAGE_ERROR, cx);
        if toast_visible
            && !self.triage_toast_invalidating
            && self.triage_retry_error != Some((snapshot.request.id, snapshot.request.revision))
        {
            cx.defer_in(window, |view, window, cx| {
                if !view.triage_toast_invalidating
                    && view.triage_retry_error.is_some_and(|(decision, revision)| {
                        view.state.selected().is_some_and(|snapshot| {
                            snapshot.request.id == decision && snapshot.request.revision != revision
                        })
                    })
                {
                    view.triage_toast_invalidating = true;
                    window.remove_toast1::<DecisionsView>(TRIAGE_ERROR, cx);
                    cx.notify();
                }
            });
        }
        if !self.state.can_answer()
            || snapshot.request.current_holder() != Some(Actor::User)
            || matches!(snapshot.away_triage, Some(AwayTriage::Ready))
        {
            return None;
        }
        let decision = snapshot.request.id;
        let revision = snapshot.request.revision;
        let label = if self.triage_retry_task.is_some() {
            "Asking Hull…"
        } else {
            "Ask Hull again"
        };
        Some(
            div()
                .debug_selector(|| "inbox-triage-obstruction".to_owned())
                .w_full()
                .on_prepaint(|bounds, window, cx| {
                    gpui_kit::base::Root::observe_content_obstruction(bounds, false, window, cx);
                })
                .px(px(spacing::LG))
                .pb(px(spacing::LG))
                .flex()
                .flex_col()
                .items_start()
                .gap(px(spacing::SM))
                .child(
                    div()
                        .debug_selector(|| "ask-hull-again-warning".to_owned())
                        .text_size(px(META_SIZE))
                        .text_color(cx.hull_theme().text_muted)
                        .child(TRIAGE_WARNING),
                )
                .when(!toast_visible, |content| {
                    content.child(
                        action_button(
                            format!("ask-hull-again-{decision}-{}", revision.get()),
                            ActionVariant::Default,
                            ActionSize::Small,
                        )
                        .label(label)
                        .accessibility_label(format!("{label}. {TRIAGE_WARNING}"))
                        .disabled(self.triage_retry_task.is_some() || self.state.answer_in_flight)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.retry_selected_triage(decision, revision, cx);
                        })),
                    )
                })
                .into_any_element(),
        )
    }

    fn retry_selected_triage(
        &mut self,
        decision: DecisionId,
        revision: DecisionRevision,
        cx: &mut Context<Self>,
    ) {
        if self.triage_retry_task.is_some()
            || !self.state.can_answer()
            || self.state.answer_in_flight
        {
            return;
        }
        let Some(snapshot) = self.state.selected().cloned() else {
            return;
        };
        if snapshot.request.id != decision
            || snapshot.request.revision != revision
            || snapshot.request.current_holder() != Some(Actor::User)
        {
            return;
        }
        let expected = match snapshot.away_triage {
            None => AwayTriageExpectation::Unattributed,
            Some(AwayTriage::Claimed { message, .. }) => AwayTriageExpectation::Claimed { message },
            Some(AwayTriage::Ready) => return,
        };
        self.triage_retry_error = None;
        self.triage_toast_invalidating = false;
        let project = snapshot.request.scope.project();
        let projects = self.state.authorized_projects.clone();
        let retry = AwayTriageRetry {
            command: CommandId::new(),
            expected_revision: revision,
            expected,
        };
        let data = self.data.clone();
        let window_handle = self.window_handle;
        self.triage_retry_task = Some(cx.spawn(async move |this, cx| {
            let result = data
                .retry_away_triage(projects, project, decision, retry)
                .await;
            let failed = result.is_err();
            // The Runtime write continues independently if the view is closed.
            this.update(cx, |this, cx| {
                this.finish_triage_retry(decision, revision, result, cx)
            })
            .ok();
            if failed {
                cx.update_window(window_handle, |_, window, cx| {
                    super::retry_toast(
                        window,
                        cx,
                        this.clone(),
                        TRIAGE_ERROR,
                        move |view, _, cx| view.retry_selected_triage(decision, revision, cx),
                    );
                })
                .ok();
            }
        }));
        cx.notify();
    }

    fn finish_triage_retry(
        &mut self,
        decision: DecisionId,
        revision: DecisionRevision,
        result: Result<MessageId, ProjectLoadError>,
        cx: &mut Context<Self>,
    ) {
        self.triage_retry_task = None;
        self.triage_retry_error = result.is_err().then_some((decision, revision));
        self.triage_toast_invalidating = false;
        if let Err(error) = result {
            tracing::warn!(%error, "could not ask Hull again");
        }
        if self.state.selected == Some(decision) {
            self.reload_after_answer(cx);
        }
        cx.notify();
    }
}
