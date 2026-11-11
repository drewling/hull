use super::interaction::{
    BeliefEscapeTarget, BeliefRowId, CorrectionKeyAction, CorrectionKeyChord, CorrectionTarget,
    ForgetConfirmationKeyAction, UpdateKeyAction, UpdateReadiness, UserModelActivity,
    UserModelTabStop, belief_element_id, belief_escape_target, correction_form_belongs_to_belief,
    correction_key_action, correction_key_chord, forget_confirmation_key_action,
    model_controls_enabled, model_controls_status, model_update_state_reason,
    move_belief_selection, next_user_model_tab_stop, selected_belief_action,
    selected_belief_forget_evidence, toggle_belief_evidence_visibility,
    toggle_selected_belief_expansion, update_disabled_reason, update_key_action,
};
use gpui::{FocusHandle, Focusable, IntoElement, Render, Window, div, prelude::*};
use hull_core::{ModelDimension, ModelScope};
use std::collections::HashSet;

struct UpdateKeyHarness {
    before: FocusHandle,
    update: FocusHandle,
    after: FocusHandle,
    enabled: bool,
    activations: usize,
}

#[gpui::test]
fn cancelling_a_correction_restores_focus_only_while_the_list_is_current(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::runtime_data::RuntimeProjectData;
    use hull_core::{EvidenceEpisodeId, ProjectId};
    use hull_runtime::{Runtime, Store};

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().expect("model focus data directory");
    let runtime = Runtime::new(
        Store::open(root.path().join("focus.sqlite")).expect("model focus store"),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("model focus runtime");
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("model focus executor");
    let data = RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        ProjectId::new(),
        "Focus review",
    );
    let (view, window) =
        test_cx.add_window_view(move |window, cx| super::UserModelView::new(data, window, cx));
    window.update(|window, cx| {
        for next_action in 0..3 {
            let other_destination = cx.focus_handle();
            view.update(cx, |view, cx| {
                view.load_task = None;
                view.begin_correction(EvidenceEpisodeId::new(), None, window, cx);
                view.cancel_correction(window, cx);
                match next_action {
                    1 => view.begin_correction(EvidenceEpisodeId::new(), None, window, cx),
                    2 => other_destination.focus(window, cx),
                    _ => {}
                }
            });
            assert!(window.simulate_next_frame(cx) > 0);
            let model = view.read(cx);
            match next_action {
                1 => assert!(
                    model
                        .correction_input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                ),
                2 => assert!(other_destination.is_focused(window)),
                _ => assert!(model.list_focus.is_focused(window)),
            }
        }
    });
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises a real correction save through navigation, async reload and reopening the editor."
)]
async fn saving_a_correction_preserves_navigation_and_reopened_editor_focus(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::runtime_data::{RuntimeProjectData, test_support};
    use hull_core::{CommandId, LearningControls, ProjectId};
    use hull_runtime::{Runtime, RuntimeCommand, Store};

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().expect("correction focus directory");
    let runtime = Runtime::new(
        Store::open(root.path().join("correction.sqlite")).expect("correction store"),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("correction runtime");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("correction executor");
    let project = ProjectId::new();
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Correction focus".into(),
            root: root.path().to_owned(),
        }))
        .expect("correction project");
    let scope = ModelScope::Project(project);
    let snapshot = executor
        .block_on(runtime.get_or_create_default_user_model(scope.clone()))
        .expect("default model");
    executor
        .block_on(runtime.set_user_model_controls(
            CommandId::new(),
            snapshot.model,
            scope,
            snapshot.state_revision,
            LearningControls::new(true, true),
        ))
        .expect("enable learning");
    let data = RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Correction focus",
    );
    let answer = test_support::create_routed_question(&data);
    executor
        .block_on(data.answer_decision(answer))
        .expect("learn answer");
    let load_data = data.clone();
    let (view, window) =
        test_cx.add_window_view(move |window, cx| super::UserModelView::new(data, window, cx));
    let selection = window.update(|_, cx| view.read(cx).selection);
    let bundle = executor
        .block_on(load_data.load_user_model(selection, ModelScope::Project(project)))
        .result
        .expect("learned evidence");
    let episode = bundle
        .evidence
        .episodes
        .first()
        .expect("learned answer")
        .id();
    let other_destination = window.update(|window, cx| {
        let other_destination = cx.focus_handle();
        view.update(cx, |view, cx| {
            view.load_task = None;
            view.loading = false;
            view.bundle = Some(bundle);
            view.begin_correction(episode, None, window, cx);
            view.correction_input.update(cx, |input, cx| {
                input.set_value("Use the corrected answer", window, cx);
            });
            view.save_correction(episode, window, cx);
            assert!(view.activity.is_busy());
        });
        other_destination.focus(window, cx);
        other_destination
    });
    window
        .condition(&view, |view, _| !view.activity.is_busy() && !view.loading)
        .await;
    window.update(|window, cx| {
        assert!(other_destination.is_focused(window));
        let model = view.read(cx);
        assert!(model.correcting.is_none());
        assert!(
            model
                .notice
                .as_deref()
                .is_some_and(|notice| notice.starts_with("Saved."))
        );
        assert!(
            model
                .bundle
                .as_ref()
                .expect("reloaded model")
                .evidence
                .episodes
                .iter()
                .any(|episode| episode.selection_or_correction() == "Use the corrected answer")
        );
        view.update(cx, |view, cx| {
            view.begin_correction(episode, None, window, cx)
        });
        window.simulate_next_frame(cx);
        assert!(
            view.read(cx)
                .correction_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        );
    });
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

#[test]
fn update_key_action_only_accepts_unmodified_enter_and_space_when_enabled() {
    for key in ["enter", "space"] {
        assert_eq!(
            update_key_action(key, false, CorrectionKeyChord::Plain, false),
            UpdateKeyAction::Activate
        );
    }
}

#[gpui::test]
fn user_model_keyboard_controls_preserve_readiness_and_accessibility(
    test_cx: &mut gpui::TestAppContext,
) {
    assert_eq!(model_controls_status(false, true), Some("Loading…"));
    assert_eq!(
        model_controls_status(false, false),
        Some("Status unavailable")
    );
    assert!(!model_controls_enabled(
        false,
        true,
        false,
        UserModelActivity::Idle
    ));
    assert!(model_controls_enabled(
        true,
        false,
        false,
        UserModelActivity::Idle
    ));
    assert_eq!(
        model_update_state_reason(false, false, false),
        Some("Status unavailable.")
    );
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

    let visible = [
        UserModelTabStop::Scope,
        UserModelTabStop::Learn,
        UserModelTabStop::Suggest,
        UserModelTabStop::Update,
        UserModelTabStop::Beliefs,
    ];
    for pair in visible.windows(2) {
        assert_eq!(
            next_user_model_tab_stop(pair[0], false, true),
            Some(pair[1])
        );
    }
    assert_eq!(
        next_user_model_tab_stop(UserModelTabStop::Suggest, false, false),
        Some(UserModelTabStop::Beliefs)
    );
    assert_eq!(
        next_user_model_tab_stop(UserModelTabStop::Beliefs, true, false),
        Some(UserModelTabStop::Suggest)
    );

    let mut element_ids = HashSet::new();
    for index in 0..2 {
        for kind in ["belief-expand", "belief-edit", "belief-expansion"] {
            assert!(
                element_ids.insert(belief_element_id(kind, ModelDimension::Priorities, index,))
            );
        }
    }

    test_cx.update(crate::theme::init_test_app);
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
fn correction_keys_map_to_explicit_actions() {
    assert_eq!(
        correction_key_action("escape", false, CorrectionKeyChord::Plain, false),
        CorrectionKeyAction::Cancel
    );
    assert_eq!(
        correction_key_action("enter", false, CorrectionKeyChord::Plain, true),
        CorrectionKeyAction::Save
    );
    assert_eq!(
        correction_key_action("enter", false, CorrectionKeyChord::OtherModified, true),
        CorrectionKeyAction::Ignore
    );
    assert_eq!(
        belief_escape_target(true, true),
        BeliefEscapeTarget::Correction
    );
    assert_eq!(
        belief_escape_target(false, true),
        BeliefEscapeTarget::ForgetConfirmation
    );
}

#[test]
fn correction_form_stays_with_its_belief_when_evidence_is_shared() {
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

#[test]
fn selected_belief_actions_target_the_selected_row() {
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
        selected_belief_action(&rows, Some(&selected)),
        Some(&rows[1])
    );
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

    let expanded = toggle_selected_belief_expansion(&rows, Some(&selected), None);
    assert_eq!(expanded, Some(rows[1].clone()));
    assert_eq!(
        toggle_selected_belief_expansion(&rows, Some(&selected), expanded.as_ref()),
        None
    );
    let visible = toggle_belief_evidence_visibility(None, &rows[1]);
    assert_eq!(visible, Some(rows[1].clone()));
    assert_eq!(
        toggle_belief_evidence_visibility(visible.as_ref(), &rows[1]),
        None
    );
}
