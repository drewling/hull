//! Ask Hull to review a question again.
#[cfg(test)]
mod host_tests;
#[cfg(test)]
mod tests;
use super::{CommandId, Context, DecisionId, DecisionsView};
use crate::{
    runtime_data::ProjectLoadError,
    theme::{ActiveHullTheme as _, META_SIZE, spacing},
};
use gpui::{div, prelude::*, px};
use gpui_component::{Disableable, Sizable, button::Button};
use hull_core::{Actor, AwayTriage, AwayTriageExpectation, AwayTriageRetry, MessageId};

const TRIAGE_ERROR: &str = "Couldn’t ask Hull.";
const TRIAGE_WARNING: &str = "An earlier attempt may still be running or may already have acted.";

impl DecisionsView {
    pub(super) fn render_triage_retry(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let snapshot = self.state.selected()?;
        if !self.state.can_answer()
            || snapshot.request.current_holder() != Some(Actor::User)
            || matches!(snapshot.away_triage, Some(AwayTriage::Ready))
        {
            return None;
        }
        let label = if self.triage_retry_task.is_some() {
            "Asking Hull…"
        } else {
            "Ask Hull again"
        };
        Some(
            div()
                .w_full()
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
                .child(
                    Button::new("ask-hull-again")
                        .label(label)
                        .accessibility_label(format!("{label}. {TRIAGE_WARNING}"))
                        .small()
                        .outline()
                        .disabled(self.triage_retry_task.is_some() || self.state.answer_in_flight)
                        .on_click(cx.listener(|this, _, _, cx| this.retry_selected_triage(cx))),
                )
                .into_any_element(),
        )
    }

    fn retry_selected_triage(&mut self, cx: &mut Context<Self>) {
        if self.triage_retry_task.is_some()
            || !self.state.can_answer()
            || self.state.answer_in_flight
        {
            return;
        }
        let Some(snapshot) = self.state.selected().cloned() else {
            return;
        };
        if snapshot.request.current_holder() != Some(Actor::User) {
            return;
        }
        let expected = match snapshot.away_triage {
            None => AwayTriageExpectation::Unattributed,
            Some(AwayTriage::Claimed { message, .. }) => AwayTriageExpectation::Claimed { message },
            Some(AwayTriage::Ready) => return,
        };
        let decision = snapshot.request.id;
        let project = snapshot.request.scope.project();
        let projects = self.state.authorized_projects.clone();
        let retry = AwayTriageRetry {
            command: CommandId::new(),
            expected_revision: snapshot.request.revision,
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
                this.finish_triage_retry(decision, result, cx)
            })
            .ok();
            if failed {
                cx.update_window(window_handle, |_, window, cx| {
                    super::retry_toast(
                        window,
                        cx,
                        this.clone(),
                        TRIAGE_ERROR,
                        move |view, _, cx| {
                            if view.state.selected == Some(decision) {
                                view.retry_selected_triage(cx);
                            }
                        },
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
        result: Result<MessageId, ProjectLoadError>,
        cx: &mut Context<Self>,
    ) {
        self.triage_retry_task = None;
        if let Err(error) = result {
            tracing::warn!(%error, "could not ask Hull again");
        }
        if self.state.selected == Some(decision) {
            self.reload_after_answer(cx);
        }
        cx.notify();
    }
}
