//! Keyboard focus and belief-list navigation for the user-model view.

use super::UserModelView;
use super::beliefs;
use super::interaction::{
    BeliefEscapeTarget, BeliefRowId, ForgetConfirmationKeyAction, UserModelTabStop,
    belief_escape_target, forget_confirmation_key_action, move_belief_selection,
    next_user_model_tab_stop, selected_belief_action, selected_belief_source,
    toggle_selected_belief_expansion,
};
use gpui::{Context, Focusable, Window};

impl UserModelView {
    pub(super) fn shows_belief_list(&self) -> bool {
        self.bundle
            .as_ref()
            .is_some_and(|bundle| bundle.snapshot.active_revision.is_some())
    }

    pub(super) fn should_render_update_row(&self) -> bool {
        let Some(bundle) = self.bundle.as_ref() else {
            return true;
        };
        self.loading
            || self.failed
            || bundle.snapshot.controls.learn_enabled()
            || bundle.snapshot.active_revision.is_some()
    }

    pub(crate) fn focus_tab_stop(
        &mut self,
        backwards: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let current = if self.list_focus.is_focused(window) {
            // Child actions inside the beliefs list keep native Tab order so the evidence
            // disclosure button is reachable in both directions. The list itself remains a
            // composite stop in the page-level focus cycle.
            Some(UserModelTabStop::Beliefs)
        } else if self.update_focus.contains_focused(window, cx) {
            Some(UserModelTabStop::Update)
        } else if self.suggest_focus.contains_focused(window, cx) {
            Some(UserModelTabStop::Suggest)
        } else if self.learn_focus.contains_focused(window, cx) {
            Some(UserModelTabStop::Learn)
        } else if self.scope_focus.contains_focused(window, cx) {
            Some(UserModelTabStop::Scope)
        } else {
            None
        };
        let Some(current) = current else {
            return false;
        };
        let update_visible = self.should_render_update_row();
        let entering_show_all = (!backwards && current == UserModelTabStop::Beliefs)
            || (backwards && update_visible && current == UserModelTabStop::Update);
        if entering_show_all && self.shows_belief_list() {
            let focus = self
                .show_all_focus
                .borrow()
                .as_ref()
                .filter(|(row_id, _)| self.expanded_belief.as_ref() == Some(row_id))
                .map(|(_, focus)| focus.clone());
            if let Some(focus) = focus {
                focus.focus(window, cx);
                self.pending_show_all_reveal.set(true);
                cx.notify();
                return true;
            }
        }
        let Some(next) = next_user_model_tab_stop(current, backwards, update_visible) else {
            return false;
        };
        if self.failed && current == UserModelTabStop::Update && !backwards {
            // Retry is the first body control after Update on either failed
            // state. Let native traversal reach it before the list or page exit.
            return false;
        }
        if self.failed && current == UserModelTabStop::Beliefs && backwards {
            // Retry is rendered immediately before the belief list on failed
            // reloads. Let native reverse traversal visit it before any
            // control higher in the Learned view.
            return false;
        }
        // Without a belief list, move out of the page instead of focusing a
        // list that is not on screen.
        if next == UserModelTabStop::Beliefs && !self.shows_belief_list() {
            window.focus_next(cx);
            cx.notify();
            return true;
        }
        if next == UserModelTabStop::Beliefs {
            let rows = self.belief_rows();
            if !self
                .selected_belief
                .as_ref()
                .is_some_and(|selected| rows.contains(selected))
            {
                self.selected_belief = rows.first().cloned();
            }
            self.pending_belief_reveal.set(true);
        }
        let next_focus = match next {
            UserModelTabStop::Scope => &self.scope_focus,
            UserModelTabStop::Learn => &self.learn_focus,
            UserModelTabStop::Suggest => &self.suggest_focus,
            UserModelTabStop::Update => &self.update_focus,
            UserModelTabStop::Beliefs => &self.list_focus,
        };
        next_focus.focus(window, cx);
        cx.notify();
        true
    }

    pub(super) fn belief_rows(&self) -> Vec<BeliefRowId> {
        self.bundle
            .as_ref()
            .and_then(|bundle| bundle.snapshot.active_revision.as_ref())
            .map(|revision| {
                beliefs::DIMENSIONS
                    .into_iter()
                    .flat_map(|dimension| {
                        revision
                            .beliefs()
                            .iter()
                            .filter(move |belief| belief.dimension() == dimension)
                            .map(BeliefRowId::from_belief)
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(super) fn handle_belief_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.is_held
            || event.keystroke.modifiers.platform
            || event.keystroke.modifiers.control
            || event.keystroke.modifiers.alt
            || self
                .correction_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
            || self.why_input.read(cx).focus_handle(cx).is_focused(window)
            || !self.list_focus.is_focused(window)
        {
            return;
        }
        let beliefs = self.belief_rows();
        let key = event.keystroke.key.to_ascii_lowercase();
        if let Some(source) = self.forgetting {
            window.prevent_default();
            match forget_confirmation_key_action(key.as_str()) {
                ForgetConfirmationKeyAction::Confirm => self.confirm_forget(source, cx),
                ForgetConfirmationKeyAction::Cancel => {
                    self.forgetting = None;
                    cx.notify();
                }
                ForgetConfirmationKeyAction::Ignore => {}
            }
            return;
        }
        if beliefs.is_empty() {
            return;
        }
        match key.as_str() {
            "j" | "down" => {
                self.selected_belief = Some(move_belief_selection(
                    &beliefs,
                    self.selected_belief.as_ref(),
                    false,
                ));
                self.pending_belief_reveal.set(true);
            }
            "k" | "up" => {
                self.selected_belief = Some(move_belief_selection(
                    &beliefs,
                    self.selected_belief.as_ref(),
                    true,
                ));
                self.pending_belief_reveal.set(true);
            }
            "enter" | "space" => {
                self.expanded_belief = toggle_selected_belief_expansion(
                    &beliefs,
                    self.selected_belief.as_ref(),
                    self.expanded_belief.as_ref(),
                );
                self.show_all_evidence = None;
                self.pending_belief_reveal
                    .set(self.expanded_belief.is_some());
            }
            "e" | "c" => {
                if let Some(row) =
                    selected_belief_action(&beliefs, self.selected_belief.as_ref()).cloned()
                    && let Some(id) = row.primary_evidence()
                {
                    self.begin_correction(id, Some(row), window, cx);
                }
            }
            "f" => {
                self.forgetting = self.bundle.as_ref().and_then(|bundle| {
                    selected_belief_source(
                        &beliefs,
                        self.selected_belief.as_ref(),
                        &bundle.evidence.episodes,
                    )
                });
            }
            "escape" => {
                match belief_escape_target(self.correcting.is_some(), self.forgetting.is_some()) {
                    BeliefEscapeTarget::Correction => self.cancel_correction(window, cx),
                    BeliefEscapeTarget::ForgetConfirmation => self.forgetting = None,
                    BeliefEscapeTarget::EvidenceExpansion => {
                        self.expanded = None;
                        self.expanded_belief = None;
                        self.show_all_evidence = None;
                    }
                }
            }
            _ => return,
        }
        window.prevent_default();
        cx.notify();
    }
}
