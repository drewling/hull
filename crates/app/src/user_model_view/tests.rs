use super::evidence::append_evidence_page;
use super::interaction::{
    BeliefEscapeTarget, BeliefRowId, CorrectionKeyAction, CorrectionKeyChord, CorrectionTarget,
    ForgetConfirmationKeyAction, UpdateKeyAction, UpdateReadiness, UserModelActivity,
    UserModelTabStop, belief_element_id, belief_escape_target, choice_count_label,
    correction_form_belongs_to_belief, correction_key_action, correction_key_chord,
    forget_confirmation_key_action, model_controls_enabled, model_controls_status,
    model_update_state_reason, move_belief_selection, next_user_model_tab_stop,
    schedule_list_focus_restore, selected_belief_action, selected_belief_forget_evidence,
    toggle_belief_evidence_visibility, toggle_selected_belief_expansion, update_disabled_reason,
    update_key_action,
};
use gpui::{FocusHandle, IntoElement, Render, Window, div, prelude::*};
use hull_core::{EventCursor, EvidenceCursor, ModelDimension, ModelScope, ProjectId, UserModelId};
use hull_runtime::{EvidenceEpisodePage, EvidencePageCursor};
use std::collections::HashSet;

struct UpdateKeyHarness {
    before: FocusHandle,
    update: FocusHandle,
    after: FocusHandle,
    enabled: bool,
    activations: usize,
}

impl Render for UpdateKeyHarness {
    fn render(&mut self, _window: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .key_context("UpdateKeyHarness")
            .tab_group()
            .tab_stop(false)
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                let modifiers = event.keystroke.modifiers;
                if event.keystroke.key != "tab"
                    || event.is_held
                    || modifiers.control
                    || modifiers.alt
                    || modifiers.platform
                    || modifiers.function
                {
                    return;
                }
                let stops = [&this.before, &this.update, &this.after];
                let Some(current) = stops.iter().position(|focus| focus.is_focused(window)) else {
                    return;
                };
                let next = if modifiers.shift {
                    (current + stops.len() - 1) % stops.len()
                } else {
                    (current + 1) % stops.len()
                };
                stops[next].focus(window, cx);
                window.prevent_default();
                cx.stop_propagation();
            }))
            .child(
                div()
                    .track_focus(&self.before)
                    .tab_stop(true)
                    .child("Before"),
            )
            .child(
                div()
                    .track_focus(&self.update)
                    .tab_stop(true)
                    .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                        if update_key_action(
                            event.keystroke.key.as_str(),
                            event.is_held,
                            correction_key_chord(event),
                            !this.enabled,
                        ) == UpdateKeyAction::Activate
                        {
                            this.activations += 1;
                            window.prevent_default();
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .child("Update"),
            )
            .child(div().track_focus(&self.after).tab_stop(true).child("After"))
    }
}

fn update_key_harness(
    window: &mut Window,
    cx: &mut gpui::Context<UpdateKeyHarness>,
    enabled: bool,
) -> UpdateKeyHarness {
    let before = cx.focus_handle().tab_stop(true);
    let update = cx.focus_handle().tab_stop(true);
    let after = cx.focus_handle().tab_stop(true);
    before.focus(window, cx);
    UpdateKeyHarness {
        before,
        update,
        after,
        enabled,
        activations: 0,
    }
}

struct CorrectionFocusHarness {
    list_focus: gpui::FocusHandle,
    correction_focus: gpui::FocusHandle,
    correction_open: bool,
    pending_list_focus_restore: Option<gpui::FocusHandle>,
}

impl Render for CorrectionFocusHarness {
    fn render(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl IntoElement {
        if let Some(focus) = self.pending_list_focus_restore.take() {
            schedule_list_focus_restore(focus, window, cx);
        }
        div()
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                let action = correction_key_action(
                    event.keystroke.key.as_str(),
                    event.is_held,
                    correction_key_chord(event),
                    this.correction_focus.is_focused(window),
                );
                if action == CorrectionKeyAction::Ignore {
                    return;
                }
                this.correction_open = false;
                this.pending_list_focus_restore = Some(this.list_focus.clone());
                window.prevent_default();
                cx.stop_propagation();
                cx.notify();
            }))
            .child(
                div()
                    .track_focus(&self.list_focus)
                    .tab_stop(true)
                    .child("Beliefs"),
            )
            .when(self.correction_open, |element| {
                element.child(
                    div()
                        .track_focus(&self.correction_focus)
                        .tab_stop(true)
                        .child("Correction"),
                )
            })
    }
}

fn correction_focus_harness(
    window: &mut gpui::Window,
    cx: &mut gpui::Context<CorrectionFocusHarness>,
) -> CorrectionFocusHarness {
    let list_focus = cx.focus_handle().tab_stop(true);
    let correction_focus = cx.focus_handle().tab_stop(true);
    correction_focus.focus(window, cx);
    CorrectionFocusHarness {
        list_focus,
        correction_focus,
        correction_open: true,
        pending_list_focus_restore: None,
    }
}

#[test]
fn update_key_action_only_accepts_unmodified_enter_and_space_when_enabled() {
    for key in ["enter", "space"] {
        assert_eq!(
            update_key_action(key, false, CorrectionKeyChord::Plain, false),
            UpdateKeyAction::Activate
        );
    }
    assert_eq!(
        update_key_action("enter", false, CorrectionKeyChord::Platform, false),
        UpdateKeyAction::Ignore
    );
    assert_eq!(
        update_key_action("space", true, CorrectionKeyChord::Plain, false),
        UpdateKeyAction::Ignore
    );
    assert_eq!(
        update_key_action("enter", false, CorrectionKeyChord::Plain, true),
        UpdateKeyAction::Ignore
    );
}

#[test]
fn disabled_update_reason_is_specific_to_scope_controls_and_route() {
    assert_eq!(
        update_disabled_reason(
            UserModelActivity::Idle,
            &ModelScope::OwnerGlobal,
            true,
            true,
            UpdateReadiness::Ready,
        ),
        Some("Switch to This project to rebuild the model.")
    );
    assert_eq!(
        update_disabled_reason(
            UserModelActivity::Idle,
            &ModelScope::Project(hull_core::ProjectId::new()),
            false,
            true,
            UpdateReadiness::Ready,
        ),
        Some("Turn on Learn to rebuild your model.")
    );
    assert_eq!(
        update_disabled_reason(
            UserModelActivity::Idle,
            &ModelScope::Project(hull_core::ProjectId::new()),
            true,
            false,
            UpdateReadiness::Ready,
        ),
        Some("Turn on Suggest answers to rebuild your model.")
    );
    assert_eq!(
        update_disabled_reason(
            UserModelActivity::Idle,
            &ModelScope::Project(hull_core::ProjectId::new()),
            true,
            true,
            UpdateReadiness::MissingRoute,
        ),
        Some("Connect or sign in to a provider to rebuild your model.")
    );
    assert_eq!(
        update_disabled_reason(
            UserModelActivity::Updating,
            &ModelScope::Project(hull_core::ProjectId::new()),
            true,
            true,
            UpdateReadiness::Ready,
        ),
        None
    );
}

#[test]
fn learned_controls_do_not_report_unknown_settings_as_off() {
    assert_eq!(model_controls_status(false, true), Some("Loading…"));
    assert_eq!(model_controls_status(true, true), Some("Loading…"));
    assert_eq!(
        model_controls_status(false, false),
        Some("Status unavailable")
    );
    assert_eq!(model_controls_status(true, false), None);

    assert!(!model_controls_enabled(
        true,
        false,
        true,
        UserModelActivity::Idle
    ));
    assert!(!model_controls_enabled(
        false,
        false,
        true,
        UserModelActivity::Idle
    ));
    assert!(!model_controls_enabled(
        true,
        true,
        false,
        UserModelActivity::Idle
    ));
    assert!(!model_controls_enabled(
        true,
        false,
        false,
        UserModelActivity::Mutating
    ));
    assert!(model_controls_enabled(
        true,
        false,
        false,
        UserModelActivity::Idle
    ));

    assert_eq!(
        model_update_state_reason(false, false, true),
        Some("Retry loading first.")
    );
    assert_eq!(
        model_update_state_reason(true, false, true),
        Some("Retry loading first.")
    );
    assert_eq!(
        model_update_state_reason(false, true, false),
        Some("Loading…")
    );
    assert_eq!(
        model_update_state_reason(false, false, false),
        Some("Status unavailable.")
    );
    assert_eq!(model_update_state_reason(true, false, false), None);
}

#[gpui::test]
fn update_is_in_tab_order_and_enter_or_space_activates_only_when_enabled(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| {
        cx.bind_keys([
            gpui::KeyBinding::new("tab", gpui::NoAction, Some("UpdateKeyHarness")),
            gpui::KeyBinding::new("shift-tab", gpui::NoAction, Some("UpdateKeyHarness")),
        ]);
    });
    let (harness, window) =
        test_cx.add_window_view(|window, cx| update_key_harness(window, cx, true));
    let stops = window.update(|_, cx| {
        let harness = harness.read(cx);
        vec![
            ("Before", harness.before.clone()),
            ("Update", harness.update.clone()),
            ("After", harness.after.clone()),
        ]
    });
    crate::focus_test_support::assert_tab_cycle(window, &stops, 0);
    window.update(|window, cx| {
        let focus = harness.read(cx).update.clone();
        focus.focus(window, cx);
    });
    window.simulate_keystrokes("enter");
    window.simulate_keystrokes("space");
    window.run_until_parked();
    assert_eq!(window.update(|_, cx| harness.read(cx).activations), 2);

    let (disabled, disabled_window) =
        test_cx.add_window_view(|window, cx| update_key_harness(window, cx, false));
    disabled_window.update(|window, cx| {
        let focus = disabled.read(cx).update.clone();
        focus.focus(window, cx);
    });
    disabled_window.simulate_keystrokes("enter");
    disabled_window.simulate_keystrokes("space");
    disabled_window.run_until_parked();
    assert_eq!(
        disabled_window.update(|_, cx| disabled.read(cx).activations),
        0
    );
}

#[test]
fn repeated_beliefs_have_distinct_accessibility_element_ids() {
    let rows = [
        (ModelDimension::Priorities, 0),
        (ModelDimension::Priorities, 1),
        (ModelDimension::Tradeoffs, 0),
    ];
    let mut ids = HashSet::new();

    for (dimension, index) in rows {
        for kind in ["belief-expand", "belief-edit", "belief-expansion"] {
            assert!(ids.insert(belief_element_id(kind, dimension, index)));
        }
    }
}

#[test]
fn choice_count_labels_use_singular_for_one_and_plural_otherwise() {
    assert_eq!(choice_count_label(1), "1 choice");
    assert_eq!(choice_count_label(0), "0 choices");
    assert_eq!(choice_count_label(2), "2 choices");
}

#[test]
fn user_model_tab_order_runs_forward_and_back_across_controls_and_beliefs() {
    let forward = [
        UserModelTabStop::Scope,
        UserModelTabStop::Learn,
        UserModelTabStop::Suggest,
        UserModelTabStop::Update,
        UserModelTabStop::Import,
        UserModelTabStop::Beliefs,
    ];
    for pair in forward.windows(2) {
        assert_eq!(next_user_model_tab_stop(pair[0], false), Some(pair[1]));
    }
    assert_eq!(
        next_user_model_tab_stop(UserModelTabStop::Beliefs, false),
        None
    );

    for pair in forward.windows(2).rev() {
        assert_eq!(next_user_model_tab_stop(pair[1], true), Some(pair[0]));
    }
    assert_eq!(
        next_user_model_tab_stop(UserModelTabStop::Scope, true),
        None
    );
}

#[test]
fn escape_closes_the_most_local_user_model_editor_first() {
    assert_eq!(
        belief_escape_target(true, true),
        BeliefEscapeTarget::Correction
    );
    assert_eq!(
        belief_escape_target(false, true),
        BeliefEscapeTarget::ForgetConfirmation
    );
    assert_eq!(
        belief_escape_target(false, false),
        BeliefEscapeTarget::EvidenceExpansion
    );
}

#[test]
fn correction_key_actions_preserve_escape_and_focus_behavior() {
    assert_eq!(
        correction_key_action("escape", false, CorrectionKeyChord::Plain, false),
        CorrectionKeyAction::Cancel
    );
    assert_eq!(
        correction_key_action("escape", true, CorrectionKeyChord::Plain, true),
        CorrectionKeyAction::Ignore
    );
    assert_eq!(
        correction_key_action("enter", false, CorrectionKeyChord::Plain, true),
        CorrectionKeyAction::Save
    );
    assert_eq!(
        correction_key_action("enter", false, CorrectionKeyChord::Platform, true),
        CorrectionKeyAction::Save
    );
    assert_eq!(
        correction_key_action("enter", false, CorrectionKeyChord::OtherModified, true),
        CorrectionKeyAction::Ignore
    );
    assert_eq!(
        correction_key_action("enter", false, CorrectionKeyChord::Plain, false),
        CorrectionKeyAction::Ignore
    );
}

#[test]
fn enter_and_command_enter_save_while_shift_enter_remains_unhandled() {
    assert_eq!(
        correction_key_action("enter", false, CorrectionKeyChord::Plain, true),
        CorrectionKeyAction::Save
    );
    assert_eq!(
        correction_key_action("enter", false, CorrectionKeyChord::Platform, true),
        CorrectionKeyAction::Save
    );
    assert_eq!(
        correction_key_action("enter", false, CorrectionKeyChord::OtherModified, true),
        CorrectionKeyAction::Ignore
    );
}

#[test]
fn correction_form_is_owned_by_one_belief_when_rows_share_evidence() {
    let shared_episode = hull_core::EvidenceEpisodeId::new();
    let first = BeliefRowId {
        dimension: ModelDimension::Priorities,
        condition: "when planning".into(),
        belief: "ship a small slice".into(),
        supporting: vec![shared_episode],
        counterexamples: Vec::new(),
    };
    let second = BeliefRowId {
        dimension: ModelDimension::Priorities,
        condition: "when reviewing".into(),
        belief: "keep changes verifiable".into(),
        supporting: vec![shared_episode],
        counterexamples: Vec::new(),
    };
    let target = CorrectionTarget {
        episode: shared_episode,
        belief_row: Some(first.clone()),
    };

    assert!(correction_form_belongs_to_belief(Some(&target), &first));
    assert!(!correction_form_belongs_to_belief(Some(&target), &second));
    assert!(!correction_form_belongs_to_belief(
        Some(&CorrectionTarget {
            episode: shared_episode,
            belief_row: None,
        }),
        &first,
    ));
}

#[gpui::test]
fn closing_correction_restores_focus_to_the_belief_list(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let (harness, window) = test_cx.add_window_view(correction_focus_harness);
    window.simulate_keystrokes("escape");
    window.run_until_parked();
    window.update(|window, cx| {
        assert_eq!(window.simulate_next_frame(cx), 1);
    });
    window.update(|window, cx| {
        let harness = harness.read(cx);
        assert!(!harness.correction_open);
        assert!(harness.list_focus.is_focused(window));
    });
}

#[gpui::test]
fn saving_correction_restores_focus_to_the_belief_list(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let (harness, window) = test_cx.add_window_view(correction_focus_harness);
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    window.update(|window, cx| {
        assert_eq!(window.simulate_next_frame(cx), 1);
    });
    window.update(|window, cx| {
        let harness = harness.read(cx);
        assert!(!harness.correction_open);
        assert!(harness.list_focus.is_focused(window));
    });
}

#[test]
fn forget_targets_the_selected_belief_and_confirmation_keys_are_explicit() {
    let rows = (0..3)
        .map(|_| {
            let evidence = hull_core::EvidenceEpisodeId::new();
            BeliefRowId {
                dimension: ModelDimension::Priorities,
                condition: "condition".into(),
                belief: evidence.to_string(),
                supporting: vec![evidence],
                counterexamples: Vec::new(),
            }
        })
        .collect::<Vec<_>>();
    let selected = move_belief_selection(&rows, None, false);
    let selected = move_belief_selection(&rows, Some(&selected), false);

    assert_eq!(
        selected_belief_forget_evidence(&rows, Some(&selected)),
        rows[1].primary_evidence()
    );
    assert_eq!(
        forget_confirmation_key_action("enter"),
        ForgetConfirmationKeyAction::Confirm
    );
    assert_eq!(
        forget_confirmation_key_action("escape"),
        ForgetConfirmationKeyAction::Cancel
    );
    assert_eq!(
        forget_confirmation_key_action("f"),
        ForgetConfirmationKeyAction::Ignore
    );
}

#[test]
fn enter_expands_and_collapses_the_selected_belief_not_the_first_row() {
    let rows = (0..3)
        .map(|_| {
            let evidence = hull_core::EvidenceEpisodeId::new();
            BeliefRowId {
                dimension: ModelDimension::Priorities,
                condition: "condition".into(),
                belief: evidence.to_string(),
                supporting: vec![evidence],
                counterexamples: Vec::new(),
            }
        })
        .collect::<Vec<_>>();
    let selected = move_belief_selection(&rows, None, false);
    let selected = move_belief_selection(&rows, Some(&selected), false);
    let expanded = toggle_selected_belief_expansion(&rows, Some(&selected), None);
    assert_eq!(expanded, Some(rows[1].clone()));
    assert_eq!(
        toggle_selected_belief_expansion(&rows, Some(&selected), expanded.as_ref()),
        None
    );
}

#[test]
fn evidence_expansion_switches_beliefs_and_show_fewer_restores_the_preview() {
    let evidence = hull_core::EvidenceEpisodeId::new();
    let first = BeliefRowId {
        dimension: ModelDimension::Priorities,
        condition: "condition".into(),
        belief: "belief".into(),
        supporting: vec![evidence],
        counterexamples: Vec::new(),
    };
    let mut second = first.clone();
    second.condition = "another condition".into();

    let expanded = toggle_belief_evidence_visibility(None, &first);
    assert_eq!(expanded, Some(first));
    let switched = toggle_belief_evidence_visibility(expanded.as_ref(), &second);
    assert_eq!(switched, Some(second.clone()));
    assert_eq!(
        toggle_belief_evidence_visibility(switched.as_ref(), &second),
        None
    );
}

#[test]
fn keyboard_action_targets_the_second_selected_belief_identity() {
    let rows = (0..3)
        .map(|_| {
            let evidence = hull_core::EvidenceEpisodeId::new();
            BeliefRowId {
                dimension: ModelDimension::Priorities,
                condition: "condition".into(),
                belief: evidence.to_string(),
                supporting: vec![evidence],
                counterexamples: Vec::new(),
            }
        })
        .collect::<Vec<_>>();

    let after_first_down = move_belief_selection(&rows, None, false);
    let after_second_down = move_belief_selection(&rows, Some(&after_first_down), false);
    let selected = selected_belief_action(&rows, Some(&after_second_down));

    assert_eq!(selected, Some(&rows[1]));
    assert_eq!(
        selected.and_then(BeliefRowId::primary_evidence),
        rows[1].primary_evidence()
    );
}

#[test]
fn evidence_page_failure_and_stale_cursor_preserve_the_retry_position() {
    let cursor = EvidencePageCursor {
        model: UserModelId::new(),
        scope: ModelScope::Project(ProjectId::new()),
        high_water: EvidenceCursor::new(2),
        after: Some(EvidenceCursor::new(1)),
    };
    let mut current = EvidenceEpisodePage {
        episodes: Vec::new(),
        high_water: cursor.high_water,
        next: Some(cursor.clone()),
        event_cursor: EventCursor::new(1),
    };
    let original = current.clone();

    assert!(!append_evidence_page(&mut current, &cursor, Err(())));
    assert_eq!(current, original);

    let stale_cursor = EvidencePageCursor {
        after: Some(EvidenceCursor::new(0)),
        ..cursor.clone()
    };
    let exhausted_page = EvidenceEpisodePage {
        episodes: Vec::new(),
        high_water: cursor.high_water,
        next: None,
        event_cursor: EventCursor::new(2),
    };
    assert!(!append_evidence_page(
        &mut current,
        &stale_cursor,
        Ok::<_, ()>(exhausted_page.clone())
    ));
    assert_eq!(current, original);

    assert!(append_evidence_page(
        &mut current,
        &cursor,
        Ok::<_, ()>(exhausted_page)
    ));
    assert!(current.next.is_none());
    assert_eq!(current.event_cursor, EventCursor::new(2));
}
