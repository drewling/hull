//! Correction editing, saving, and forgetting actions for the user-model view.

use super::UserModelView;
use super::interaction::{
    BeliefRowId, CorrectionKeyAction, CorrectionTarget, UserModelActivity, correction_key_action,
    correction_key_chord,
};
use gpui::{Context, Focusable, Window};
use hull_core::{Actor, CommandId, EvidenceEpisode, EvidenceEpisodeInput, EvidenceTrust};
use hull_runtime::CorrectUserModelEvidenceInput;
use std::time::Duration;

impl UserModelView {
    pub(super) fn save_correction(
        &mut self,
        episode_id: hull_core::EvidenceEpisodeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.activity.is_busy() {
            return;
        }
        let Some(bundle) = &self.bundle else {
            return;
        };
        let Some(original) = bundle
            .evidence
            .episodes
            .iter()
            .find(|episode| episode.id() == episode_id)
            .cloned()
        else {
            return;
        };
        let Some(source) = bundle
            .sources
            .sources
            .iter()
            .find(|source| source.id() == original.source())
            .cloned()
        else {
            self.notice_is_error = false;
            self.notice = Some("This choice's source is no longer available.".into());
            cx.notify();
            return;
        };
        let correction = self.correction_input.read(cx).value().to_string();
        if correction.trim().is_empty() {
            return;
        }
        let why = self.why_input.read(cx).value().to_string();
        let now = hull_core::Timestamp::now();
        let Ok(episode) = EvidenceEpisode::new(EvidenceEpisodeInput {
            id: hull_core::EvidenceEpisodeId::new(),
            source: source.id(),
            source_revision: source.revision().clone(),
            origin_event: None,
            dedup_key: format!("correction-{}", CommandId::new()),
            scope: self.scope.clone(),
            actor: Actor::User,
            trust: EvidenceTrust::ExplicitUser,
            situation: original.situation().to_owned(),
            options: original.options().to_vec(),
            selection_or_correction: correction,
            rationale: (!why.trim().is_empty()).then_some(why),
            supersedes: Some(original.id()),
            occurred_at: Some(now),
            recorded_at: now,
        }) else {
            self.notice_is_error = false;
            self.notice = Some("That correction is too long. Shorten it and try again.".into());
            cx.notify();
            return;
        };
        let input = CorrectUserModelEvidenceInput {
            command_id: CommandId::new(),
            model: bundle.snapshot.model,
            scope: self.scope.clone(),
            expected_state: bundle.snapshot.state_revision,
            source,
            episode,
        };
        let data = self.data.clone();
        let selection = self.selection;
        let window_handle = window.window_handle();
        let focus_before_save = window.focused(cx);
        self.activity = UserModelActivity::Mutating;
        cx.spawn(async move |this, cx| {
            let outcome = data.correct_user_model(input).await;
            let restore_focus = this
                .update(cx, |this, cx| {
                    if this.selection != selection {
                        return false;
                    }
                    this.activity = UserModelActivity::Idle;
                    if outcome.is_ok() {
                        this.show_saved_notice(cx);
                        this.correcting = None;
                        this.reload(cx);
                        true
                    } else {
                        this.notice_is_error = false;
                        this.notice = Some(
                            "Could not save this correction. Your text is still here. Try again."
                                .into(),
                        );
                        this.reload(cx);
                        false
                    }
                })
                .unwrap_or(false);
            if restore_focus {
                let _ = cx.update_window(window_handle, |_, window, app| {
                    let _ = this.update(app, |this, cx| {
                        if this.correcting.is_none()
                            && focus_before_save
                                .as_ref()
                                .is_some_and(|focus| focus.is_focused(window))
                        {
                            this.restore_list_focus(window, cx);
                        }
                    });
                });
            }
        })
        .detach();
    }

    pub(super) fn show_saved_notice(&mut self, cx: &mut Context<Self>) {
        self.notice_is_error = false;
        self.notice = Some("Saved. Hull will use it from the next update.".into());
        self.notice_revision = self.notice_revision.wrapping_add(1);
        self.notice_fading_revision = None;
        let notice_revision = self.notice_revision;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = this.update(cx, |this, cx| {
                if this.notice_revision != notice_revision
                    || this.notice.as_deref()
                        != Some("Saved. Hull will use it from the next update.")
                {
                    return;
                }
                this.notice_fading_revision = Some(notice_revision);
                cx.notify();
            });
            cx.background_executor()
                .timer(Duration::from_millis(240))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.notice_revision == notice_revision
                    && this.notice_fading_revision == Some(notice_revision)
                {
                    this.notice = None;
                    this.notice_is_error = false;
                    this.notice_fading_revision = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn begin_correction(
        &mut self,
        episode: hull_core::EvidenceEpisodeId,
        belief_row: Option<BeliefRowId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.correcting = Some(CorrectionTarget {
            episode,
            belief_row: belief_row.clone(),
        });
        self.expanded = Some(episode);
        self.expanded_belief.clone_from(&belief_row);
        if let Some(row) = belief_row {
            self.selected_belief = Some(row);
        }
        let correction = self
            .bundle
            .as_ref()
            .and_then(|bundle| {
                bundle
                    .evidence
                    .episodes
                    .iter()
                    .find(|candidate| candidate.id() == episode)
            })
            .map_or_else(String::new, |episode| {
                episode.selection_or_correction().to_owned()
            });
        self.correction_input.update(cx, |input, cx| {
            input.set_value(correction, window, cx);
            input.select_all(window, cx);
        });
        self.why_input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.correction_input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        cx.notify();
    }

    pub(super) fn cancel_correction(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.correcting.take().is_some() {
            self.restore_list_focus(window, cx);
            cx.notify();
        }
    }

    fn restore_list_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let selection = self.selection;
        let previous_focus = window.focused(cx);
        cx.on_next_frame(window, move |this, window, cx| {
            if this.selection == selection
                && this.correcting.is_none()
                && previous_focus
                    .as_ref()
                    .is_some_and(|focus| focus.is_focused(window))
            {
                this.list_focus.focus(window, cx);
            }
        });
    }

    pub(super) fn confirm_forget(
        &mut self,
        source: hull_core::ModelSourceId,
        cx: &mut Context<Self>,
    ) {
        if self.activity.is_busy() {
            return;
        }
        let Some(bundle) = &self.bundle else {
            return;
        };
        let data = self.data.clone();
        let scope = self.scope.clone();
        let model = bundle.snapshot.model;
        let selection = self.selection;
        let state = bundle.snapshot.state_revision;
        self.activity = UserModelActivity::Mutating;
        self.forgetting = None;
        cx.spawn(async move |this, cx| {
            let outcome = data
                .forget_user_model_source(model, scope, state, source)
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.selection != selection {
                    return;
                }
                this.activity = UserModelActivity::Idle;
                if outcome.is_err() {
                    this.notice_is_error = false;
                    this.notice = Some("Changed elsewhere. Showing the latest.".into());
                }
                this.reload(cx);
            });
        })
        .detach();
    }

    pub(super) fn handle_correction_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focused_input = self
            .correction_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window)
            || self.why_input.read(cx).focus_handle(cx).is_focused(window);
        let action = correction_key_action(
            event.keystroke.key.as_str(),
            event.is_held,
            correction_key_chord(event),
            focused_input,
        );
        if action == CorrectionKeyAction::Ignore {
            return;
        }
        window.prevent_default();
        cx.stop_propagation();
        match action {
            CorrectionKeyAction::Save => {
                if let Some(episode_id) = self.correcting.as_ref().map(|target| target.episode) {
                    self.save_correction(episode_id, window, cx);
                }
            }
            CorrectionKeyAction::Cancel => self.cancel_correction(window, cx),
            CorrectionKeyAction::Ignore => {}
        }
    }
}
