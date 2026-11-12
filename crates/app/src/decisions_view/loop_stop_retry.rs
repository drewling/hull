//! Explicit run retry, separate from answering a decision or retrying an uncertain answer.
use super::*;
use crate::theme::ActiveHullTheme as _;
use hull_runtime::{InterruptedRunDecisionLink, RetryStoppedDecision};

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct LoopStopRetryState {
    links: HashMap<DecisionId, InterruptedRunDecisionLink>,
    requests: HashMap<DecisionId, RetryStoppedDecision>,
    admitted: HashSet<DecisionId>,
    errors: HashSet<DecisionId>,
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
            return;
        };
        let decision = selected.request.id;
        let project = selected.request.scope.project();
        let projects = self.state.authorized_projects.clone();
        let data = self.data.clone();
        self.loop_stop_retry.links.remove(&decision);
        self.loop_stop_retry.lookup = Some(cx.spawn(async move |this, cx| {
            let link = data.load_loop_stop_retry(projects, project, decision).await;
            // The view or window may already be closed.
            this.update(cx, |this, cx| {
                if this.state.selected != Some(decision) {
                    return;
                }
                if let Ok(Some(link)) = link {
                    this.loop_stop_retry.links.insert(decision, link);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    pub(super) fn can_retry_stopped_run(&self) -> bool {
        self.state.selected.is_some_and(|decision| {
            !self.loop_stop_retry.admitted.contains(&decision)
                && (self.loop_stop_retry.links.contains_key(&decision)
                    || self.loop_stop_retry.requests.contains_key(&decision))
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
        retry.errors.remove(&decision);
        let data = self.data.clone();
        retry.submission = Some(cx.spawn(async move |this, cx| {
            let result = data.retry_loop_stop(request).await;
            // The view or window may already be closed.
            this.update(cx, |this, cx| {
                let retry = &mut this.loop_stop_retry;
                retry.in_flight = None;
                match result {
                    Ok(()) => {
                        retry.admitted.insert(decision);
                        retry.links.remove(&decision);
                        retry.requests.remove(&decision);
                    }
                    Err(_) => {
                        retry.errors.insert(decision);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    pub(super) fn render_loop_stop_retry(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        let mut content = div().flex().flex_col().gap(px(spacing::SM));
        let Some(decision) = self.state.selected else {
            return content;
        };
        let retry = &self.loop_stop_retry;
        if retry.admitted.contains(&decision) {
            return content.child("Run retry admitted. Retrying does not answer this decision.");
        }
        if !retry.links.contains_key(&decision) && !retry.requests.contains_key(&decision) {
            return content;
        }
        let busy = retry.in_flight == Some(decision);
        let label = if busy { "Retrying run…" } else { "Retry run" };
        let shortcut = cx
            .try_global::<crate::keymap::KeymapState>()
            .and_then(|state| {
                crate::keymap::display_state_chord(crate::keymap::ActionId::RetryStoppedRun, state)
            });
        let tooltip = shortcut.map_or_else(|| label.to_owned(), |key| format!("{label} · {key}"));
        content = content
            .text_size(px(META_SIZE))
            .text_color(theme.text_muted)
            .child("Retry this stopped run without answering the decision. Your draft stays here.")
            .child(inbox_button_tooltip(
                Button::new("retry-stopped-run")
                    .label(label)
                    .small()
                    .disabled(!self.can_retry_stopped_run())
                    .on_click(cx.listener(|this, _, _, cx| this.retry_stopped_run(cx))),
                tooltip,
            ));
        if retry.errors.contains(&decision) {
            content = content.child("Retry outcome could not be confirmed. Retry again to check the same request; a changed stop will be rejected.");
        }
        content
    }
}
