//! Explicit run retry, separate from answering a decision or retrying an uncertain answer.
use super::*;
use crate::runtime_data::ProjectLoadError;
use hull_core::AttemptId;
use hull_runtime::{InterruptedRunDecisionLink, RetryStoppedDecision};

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct LoopStopRetryState {
    links: HashMap<DecisionId, InterruptedRunDecisionLink>,
    requests: HashMap<DecisionId, RetryStoppedDecision>,
    admitted: HashSet<DecisionId>,
    lookup_errors: HashSet<DecisionId>,
    submission_errors: HashSet<DecisionId>,
    lookup_for: Option<DecisionId>,
    in_flight: Option<DecisionId>,
    lookup: Option<Task<()>>,
    submission: Option<Task<()>>,
}

impl DecisionsView {
    pub(super) fn handle_loop_stop_retry_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if event.is_held
            || self.editor.read(cx).focus_handle(cx).is_focused(window)
            || !self.can_retry_stopped_run()
        {
            return false;
        }
        let matches = cx
            .try_global::<crate::keymap::KeymapState>()
            .is_some_and(|state| {
                crate::keymap::matches_state(event, crate::keymap::ActionId::RetryStoppedRun, state)
            });
        if matches {
            self.retry_stopped_run(cx);
            window.prevent_default();
        }
        matches
    }

    pub(super) fn refresh_loop_stop_retry(&mut self, cx: &mut Context<Self>) {
        let Some(selected) = self.state.selected() else {
            self.loop_stop_retry.lookup = None;
            self.loop_stop_retry.lookup_for = None;
            return;
        };
        let decision = selected.request.id;
        if self.loop_stop_retry.lookup_for == Some(decision) {
            return;
        }
        let project = selected.request.scope.project();
        let projects = if self.state.direct_detail_id() == Some(decision) {
            self.direct_decision_projects.clone()
        } else {
            self.state.authorized_projects.clone()
        };
        let data = self.data.clone();
        self.loop_stop_retry.lookup = None;
        self.loop_stop_retry.lookup_for = Some(decision);
        self.loop_stop_retry.lookup_errors.remove(&decision);
        self.loop_stop_retry.links.remove(&decision);
        self.loop_stop_retry.lookup = Some(cx.spawn(async move |this, cx| {
            let link = data.load_loop_stop_retry(projects, project, decision).await;
            let _ = this.update(cx, |this, cx| {
                this.finish_loop_stop_retry_lookup(decision, link, cx);
            });
        }));
    }

    fn finish_loop_stop_retry_lookup(
        &mut self,
        decision: DecisionId,
        result: Result<Option<InterruptedRunDecisionLink>, ProjectLoadError>,
        cx: &mut Context<Self>,
    ) {
        if self.loop_stop_retry.lookup_for != Some(decision) {
            return;
        }
        self.loop_stop_retry.lookup = None;
        self.loop_stop_retry.lookup_for = None;
        match result {
            Ok(Some(link)) => {
                self.loop_stop_retry.links.insert(decision, link);
                self.loop_stop_retry.lookup_errors.remove(&decision);
            }
            Ok(None) => {
                self.loop_stop_retry.links.remove(&decision);
                self.loop_stop_retry.lookup_errors.remove(&decision);
            }
            Err(_) => {
                self.loop_stop_retry.lookup_errors.insert(decision);
            }
        }
        cx.notify();
    }

    pub(super) fn can_retry_stopped_run(&self) -> bool {
        self.state.selected.is_some_and(|decision| {
            let retry = &self.loop_stop_retry;
            !retry.admitted.contains(&decision)
                && (retry.requests.contains_key(&decision)
                    || (retry.links.contains_key(&decision)
                        && !retry.lookup_errors.contains(&decision)))
        }) && self.loop_stop_retry.in_flight.is_none()
            && !self.state.answer_in_flight
            && self.confirmation.is_none()
    }

    pub(super) fn retry_stopped_run(&mut self, cx: &mut Context<Self>) {
        if !self.can_retry_stopped_run() {
            return;
        }
        let Some(selected) = self.state.selected() else {
            return;
        };
        let decision = selected.request.id;
        let project = selected.request.scope.project();
        let retry = &mut self.loop_stop_retry;
        let request = if let Some(request) = retry.requests.get(&decision) {
            request.clone()
        } else {
            let Some(pin) = retry.links.get(&decision).cloned() else {
                return;
            };
            let request = RetryStoppedDecision {
                command_id: CommandId::new(),
                project,
                pin,
                attempt: AttemptId::new(),
                // Runtime restores the interrupted run's durable transcript. Inbox drafts are
                // answer text, not a new model prompt, and must remain untouched.
                messages: Vec::new(),
                max_output_tokens: None,
                effort: None,
            };
            retry.requests.insert(decision, request.clone());
            request
        };
        retry.in_flight = Some(decision);
        retry.submission_errors.remove(&decision);
        let data = self.data.clone();
        retry.submission = Some(cx.spawn(async move |this, cx| {
            let result = data.retry_loop_stop(request).await;
            let _ = this.update(cx, |this, cx| {
                let retry = &mut this.loop_stop_retry;
                retry.in_flight = None;
                match result {
                    Ok(()) => {
                        retry.admitted.insert(decision);
                        retry.links.remove(&decision);
                        retry.requests.remove(&decision);
                    }
                    Err(_) => {
                        retry.submission_errors.insert(decision);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn render_loop_stop_retry(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut content = div().flex().flex_col().gap(px(spacing::SM));
        let Some(decision) = self.state.selected else {
            return content;
        };
        let retry = &self.loop_stop_retry;
        if retry.lookup_for == Some(decision) {
            content = content.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Checking for a stopped run…"),
            );
        }
        if retry.lookup_errors.contains(&decision) {
            content = content.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(spacing::SM))
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.status_error)
                            .child("Couldn't check for a stopped run."),
                    )
                    .child(
                        Button::new("check-stopped-run-lookup")
                            .label("Check again")
                            .small()
                            .outline()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh_loop_stop_retry(cx);
                            })),
                    ),
            );
        }
        if retry.admitted.contains(&decision) {
            return content.child("Run retry admitted. Retrying does not answer this decision.");
        }
        let has_request = retry.requests.contains_key(&decision);
        let has_link =
            retry.links.contains_key(&decision) && !retry.lookup_errors.contains(&decision);
        if !has_link && !has_request {
            return content;
        }
        let busy = retry.in_flight == Some(decision);
        let label = if busy { "Retrying run…" } else { "Retry run" };
        let shortcut = cx
            .try_global::<crate::keymap::KeymapState>()
            .and_then(|state| {
                crate::keymap::display_state_chord(crate::keymap::ActionId::RetryStoppedRun, state)
            });
        let label = shortcut
            .filter(|_| !busy)
            .map_or_else(|| label.to_owned(), |key| format!("{label} · {key}"));
        content = content
            .text_size(px(META_SIZE))
            .text_color(theme.text_muted)
            .child("Retry this stopped run without answering the decision. Your draft stays here.")
            .child(
                Button::new("retry-stopped-run")
                    .label(label)
                    .small()
                    .disabled(!self.can_retry_stopped_run())
                    .on_click(cx.listener(|this, _, _, cx| this.retry_stopped_run(cx))),
            );
        if retry.submission_errors.contains(&decision) {
            content = content.child("Retry outcome could not be confirmed. Retry again to check the same request; a changed stop will be rejected.");
        }
        content
    }
}
