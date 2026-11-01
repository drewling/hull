//! Keyboard recovery on the empty and failed states: Tab from Update must
//! reach the control the body actually draws (Retry or Import), never a
//! belief list that is not on screen.

use super::{BeliefRowId, ImportPanelState, ModelScope, UserModelView};
use crate::shell::runtime_data::RuntimeProjectData;
use gpui::{
    Entity, FocusHandle, IntoElement, KeyDownEvent, KeyUpEvent, Keystroke, Render,
    VisualTestContext, Window, div, prelude::*,
};
use hull_core::{
    AttemptId, BeliefUncertainty, ConditionalBelief, ConditionalBeliefInput, EvidenceEpisodeId,
    ModelDimension, ModelRevision, RunId, Timestamp, UserModelRevision, UserModelRevisionId,
    UserModelRevisionInput,
};

/// Stands in for the shell around the page: it falls back to native window
/// tab order when the page does not route Tab itself, as `AppShell` does.
struct PageHost {
    view: Entity<UserModelView>,
    after_view: FocusHandle,
}

impl Render for PageHost {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "tab" {
                    if event.keystroke.modifiers.shift {
                        window.focus_prev(cx);
                    } else {
                        window.focus_next(cx);
                    }
                }
            }))
            .child(self.view.clone())
            .child(
                div()
                    .track_focus(&self.after_view)
                    .tab_stop(true)
                    .child("After Learned"),
            )
    }
}

struct Fixture {
    root: tempfile::TempDir,
    executor: tokio::runtime::Runtime,
    data: RuntimeProjectData,
}

fn fixture() -> Fixture {
    let root = tempfile::tempdir().expect("test data directory");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime executor");
    let runtime = hull_runtime::Runtime::new(
        hull_runtime::Store::open(root.path().join("hull.sqlite")).expect("test store"),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("test runtime");
    let project = hull_core::ProjectId::new();
    executor
        .block_on(runtime.submit(hull_runtime::RuntimeCommand::CreateProject {
            command_id: hull_core::CommandId::new(),
            project,
            name: "Recovery focus".into(),
            root: Some(root.path().to_owned()),
        }))
        .expect("test project");
    let data = RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        project,
        "Recovery focus",
    );
    Fixture {
        root,
        executor,
        data,
    }
}

fn open_page<'a>(
    test_cx: &'a mut gpui::TestAppContext,
    data: &RuntimeProjectData,
) -> (Entity<PageHost>, &'a mut VisualTestContext) {
    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    let data = data.clone();
    test_cx.add_window_view(move |window, cx| PageHost {
        view: cx.new(|cx| UserModelView::new(data, window, cx)),
        after_view: cx.focus_handle().tab_stop(true),
    })
}

fn install_one_belief(view: &mut UserModelView) {
    install_beliefs(view, 1);
}

fn install_beliefs(view: &mut UserModelView, count: usize) {
    let snapshot = &view.bundle.as_ref().expect("loaded model").snapshot;
    let beliefs = (0..count)
        .map(|index| {
            ConditionalBelief::new(ConditionalBeliefInput {
                dimension: ModelDimension::Priorities,
                condition: format!("When answering project question {index}"),
                belief: format!("Prefer a concrete next step for question {index}"),
                supporting: vec![EvidenceEpisodeId::new()],
                counterexamples: Vec::new(),
                uncertainty: BeliefUncertainty::Supported,
            })
            .expect("valid test belief")
        })
        .collect();
    let revision = UserModelRevision::new(UserModelRevisionInput {
        model: snapshot.model,
        id: UserModelRevisionId::new(),
        revision: ModelRevision::new(1).expect("positive revision"),
        previous: None,
        scope: snapshot.scope.clone(),
        expected_state: snapshot.state_revision,
        evidence_cursor: snapshot.evidence_cursor,
        policy_revision: 1,
        beliefs,
        insufficient_dimensions: vec![
            ModelDimension::Tradeoffs,
            ModelDimension::Risk,
            ModelDimension::Taste,
            ModelDimension::Communication,
        ],
        generation_run: RunId::new(),
        generation_attempt: AttemptId::new(),
        schema_version: 1,
        counting_revision: 1,
        committed_at: Timestamp::now(),
    })
    .expect("valid test revision");
    view.bundle
        .as_mut()
        .expect("loaded model")
        .snapshot
        .active_revision = Some(revision);
    view.selected_belief = None;
}

#[gpui::test]
fn keyboard_navigation_keeps_the_selected_belief_inside_the_scroll_viewport(
    test_cx: &mut gpui::TestAppContext,
) {
    let fixture = fixture();
    let (host, window) = open_page(test_cx, &fixture.data);
    wait_until(&host, window, |view| !view.loading);

    const ROW_COUNT: usize = 36;
    window.update(|window, cx| {
        let view = host.read(cx).view.clone();
        view.update(cx, |view, cx| {
            install_beliefs(view, ROW_COUNT);
            view.selected_belief = view.belief_rows().first().cloned();
            view.pending_belief_reveal.set(true);
            view.list_focus.focus(window, cx);
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });

    for _ in 1..ROW_COUNT {
        window.simulate_keystrokes("down");
    }
    window.run_until_parked();
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.run_until_parked();
    window.update(|window, cx| window.draw(cx).clear(cx));
    let viewport = window
        .debug_bounds("learned-scroll-viewport")
        .expect("Learned scroll viewport is rendered");
    let selected = window
        .debug_bounds("learned-belief-row-35")
        .expect("last belief row is rendered");
    let scroll_offset = window.update(|_, cx| host.read(cx).view.read(cx).scroll_handle.offset());
    let scroll_max = window.update(|_, cx| host.read(cx).view.read(cx).scroll_handle.max_offset());
    let selected_row = window.update(|_, cx| {
        host.read(cx)
            .view
            .read(cx)
            .selected_belief
            .clone()
            .expect("keyboard navigation selects a belief")
    });
    let last_row = window.update(|_, cx| {
        host.read(cx)
            .view
            .read(cx)
            .belief_rows()
            .get(ROW_COUNT - 1)
            .cloned()
            .expect("last belief row")
    });
    assert_eq!(selected_row, last_row);
    assert!(
        selected.origin.y >= viewport.origin.y
            && selected.origin.y + selected.size.height <= viewport.origin.y + viewport.size.height,
        "keyboard-selected belief row must be fully visible; viewport={viewport:?}, selected={selected:?}, scroll_offset={scroll_offset:?}, scroll_max={scroll_max:?}"
    );
}

/// Focuses Update, presses Tab and returns what took focus.
fn tab_past_update(host: &Entity<PageHost>, window: &mut VisualTestContext) -> FocusHandle {
    window.update(|window, cx| {
        let update = host.read(cx).view.read(cx).update_focus.clone();
        update.focus(window, cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("tab");
    window.update(|window, cx| {
        window
            .focused(cx)
            .expect("Tab from Update keeps focus in the window")
    })
}

#[gpui::test]
fn tab_into_beliefs_selects_the_first_row_for_a_visible_focus_ring(
    test_cx: &mut gpui::TestAppContext,
) {
    let fixture = fixture();
    let (host, window) = open_page(test_cx, &fixture.data);
    wait_until(&host, window, |view| !view.loading);

    window.update(|window, cx| {
        let view = host.read(cx).view.clone();
        view.update(cx, |view, cx| {
            install_one_belief(view);
            view.update_focus.focus(window, cx);
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });

    window.simulate_keystrokes("tab");
    window.simulate_keystrokes("tab");
    window.update(|window, cx| {
        let view = host.read(cx).view.read(cx);
        let first = view
            .bundle
            .as_ref()
            .and_then(|bundle| bundle.snapshot.active_revision.as_ref())
            .and_then(|revision| revision.beliefs().first())
            .expect("first belief row");
        assert!(view.list_focus.is_focused(window));
        assert_eq!(
            view.selected_belief,
            Some(BeliefRowId::from_belief(first)),
            "entering the list selects the row whose focus ring is rendered"
        );
    });
}

fn assert_import_focused(host: &Entity<PageHost>, window: &mut VisualTestContext) {
    window.update(|window, cx| {
        let import = host.read(cx).view.read(cx).import_focus.clone();
        assert!(import.is_focused(window), "Tab from Update reaches Import");
    });
}

/// Shift-Tab from the recovery control goes back to Update.
fn assert_shift_tab_returns_to_update(host: &Entity<PageHost>, window: &mut VisualTestContext) {
    window.simulate_keystrokes("shift-tab");
    window.update(|window, cx| {
        let update = host.read(cx).view.read(cx).update_focus.clone();
        assert!(update.is_focused(window), "Shift-Tab returns to Update");
    });
}

fn press_enter(window: &mut VisualTestContext) {
    let keystroke = Keystroke::parse("enter").expect("enter parses");
    window.simulate_event(KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(KeyUpEvent { keystroke });
}

#[gpui::test]
fn tab_from_update_reaches_retry_after_initial_load_failure(test_cx: &mut gpui::TestAppContext) {
    let fixture = fixture();
    let (host, window) = open_page(test_cx, &fixture.data);
    wait_until(&host, window, |view| !view.loading);
    window.update(|_, cx| {
        let view = host.read(cx).view.clone();
        view.update(cx, |view, cx| {
            view.bundle = None;
            view.loading = false;
            view.failed = true;
            cx.notify();
        });
    });

    tab_past_update(&host, window);
    window.update(|window, cx| {
        let view = host.read(cx).view.read(cx);
        assert!(view.failed);
        assert!(
            !view.import_focus.is_focused(window),
            "the hidden Import panel is not a focus target on initial failure"
        );
    });
    assert_shift_tab_returns_to_update(&host, window);

    tab_past_update(&host, window);
    press_enter(window);
    wait_until(&host, window, |view| view.bundle.is_some());
    window.update(|_, cx| {
        assert!(
            !host.read(cx).view.read(cx).failed,
            "Enter on the focused Retry reloads the model"
        );
    });
}

#[gpui::test]
fn keyboard_scope_change_discards_selected_import_preview(test_cx: &mut gpui::TestAppContext) {
    let fixture = fixture();
    let import_path = fixture.root.path().join("decision.jsonl");
    std::fs::write(
        &import_path,
        r#"{"schema_version":1,"decision_id":"test-decision","situation":"A test decision","options":["first","second"],"selection_or_correction":"first"}"#,
    )
    .expect("write local import fixture");
    let preview = fixture
        .executor
        .block_on(
            fixture
                .data
                .preview_user_model_import(vec![import_path.clone()]),
        )
        .expect("preview local import fixture");
    let candidate_id = preview.sources()[0].candidates()[0].id().to_owned();
    let (host, window) = open_page(test_cx, &fixture.data);
    wait_until(&host, window, |view| !view.loading);
    window.update(|window, cx| {
        let view = host.read(cx).view.clone();
        view.update(cx, |view, cx| {
            view.import_panel = ImportPanelState {
                paths: vec![import_path],
                preview: Some(preview),
                selected: [(0, candidate_id)].into_iter().collect(),
                ..ImportPanelState::default()
            };
            view.scope_focus.focus(window, cx);
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });

    window.simulate_keystrokes("right");
    wait_until(&host, window, |view| {
        matches!(view.scope, ModelScope::OwnerGlobal) && !view.loading
    });
    window.update(|_, cx| {
        let view = host.read(cx).view.read(cx);
        assert!(matches!(view.scope, ModelScope::OwnerGlobal));
        assert!(view.import_panel.preview.is_none());
        assert!(view.import_panel.selected.is_empty());
        assert_eq!(view.import_panel.paths.len(), 0);
        assert!(!view.import_panel.picker_open);
        assert!(!view.import_panel.loading);
    });
}

#[gpui::test]
fn reload_clears_import_picker_and_preview_loading_state(test_cx: &mut gpui::TestAppContext) {
    let fixture = fixture();
    let (host, window) = open_page(test_cx, &fixture.data);
    wait_until(&host, window, |view| !view.loading);
    let previous_selection = window.update(|_, cx| host.read(cx).view.read(cx).selection);
    window.update(|_, cx| {
        let view = host.read(cx).view.clone();
        view.update(cx, |view, cx| {
            view.import_panel.picker_open = true;
            view.import_panel.loading = true;
            view.import_panel
                .selected
                .insert((0, "stale-selection".into()));
            view.reload(cx);
            assert_ne!(view.selection, previous_selection);
            assert!(!view.import_panel.picker_open);
            assert!(!view.import_panel.loading);
            assert!(view.import_panel.selected.is_empty());
            assert!(view.import_panel.preview.is_none());
        });
    });
    wait_until(&host, window, |view| !view.loading);
}

/// Waits for the view's Runtime-backed load, which completes off the
/// gpui executor.
fn wait_until(
    host: &Entity<PageHost>,
    window: &mut VisualTestContext,
    done: impl Fn(&UserModelView) -> bool,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        window.run_until_parked();
        if window.update(|_, cx| done(host.read(cx).view.read(cx))) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "user model did not reload"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[gpui::test]
fn tab_from_update_reaches_import_when_nothing_is_learned(test_cx: &mut gpui::TestAppContext) {
    let fixture = fixture();
    let (host, window) = open_page(test_cx, &fixture.data);
    wait_until(&host, window, |view| !view.loading);
    window.update(|_, cx| {
        let view = host.read(cx).view.read(cx);
        let bundle = view.bundle.as_ref().expect("a fresh model loads");
        assert!(
            bundle.snapshot.active_revision.is_none(),
            "a fresh model has learned nothing"
        );
    });

    tab_past_update(&host, window);
    assert_import_focused(&host, window);
    press_enter(window);
    window.update(|_, cx| {
        assert!(
            host.read(cx).view.read(cx).import_panel.picker_open,
            "Enter on the focused empty-state Import opens the picker"
        );
    });
}

#[gpui::test]
fn first_import_error_has_one_keyboard_import_target(test_cx: &mut gpui::TestAppContext) {
    let fixture = fixture();
    let (host, window) = open_page(test_cx, &fixture.data);
    wait_until(&host, window, |view| !view.loading);
    window.update(|_, cx| {
        let view = host.read(cx).view.clone();
        view.update(cx, |view, cx| {
            let bundle = view.bundle.as_ref().expect("the fresh model loads");
            assert!(bundle.snapshot.active_revision.is_none());
            view.import_panel.error = Some("The selected file could not be read.".into());
            assert!(view.shows_import_panel());
            assert!(
                !view.shows_empty_import_action(),
                "the empty-state CTA must not duplicate the panel Import control"
            );
            assert!(view.has_import_tab_stop());
            cx.notify();
        });
    });
    window.update(|window, cx| window.draw(cx).clear(cx));

    tab_past_update(&host, window);
    assert_import_focused(&host, window);
    press_enter(window);
    window.update(|_, cx| {
        assert!(
            host.read(cx).view.read(cx).import_panel.picker_open,
            "Enter activates the sole Import control while the first import has an error"
        );
    });
}

#[gpui::test]
fn tab_skips_disabled_import_while_files_are_loading(test_cx: &mut gpui::TestAppContext) {
    let fixture = fixture();
    let (host, window) = open_page(test_cx, &fixture.data);
    wait_until(&host, window, |view| !view.loading);
    window.update(|_, cx| {
        let view = host.read(cx).view.clone();
        view.update(cx, |view, cx| {
            view.import_panel.loading = true;
            assert!(view.shows_import_panel());
            assert!(view.import_action_disabled());
            assert!(
                !view.has_import_tab_stop(),
                "a disabled Import control is not a page tab stop"
            );
            cx.notify();
        });
    });
    window.update(|window, cx| window.draw(cx).clear(cx));

    tab_past_update(&host, window);
    window.update(|window, cx| {
        let view = host.read(cx).view.read(cx);
        assert!(!view.import_focus.is_focused(window));
        assert!(
            host.read(cx).after_view.is_focused(window),
            "Tab skips the disabled Import wrapper while files are loading"
        );
    });
}

#[gpui::test]
fn failed_empty_reload_keeps_retry_before_import_in_both_tab_directions(
    test_cx: &mut gpui::TestAppContext,
) {
    let fixture = fixture();
    let (host, window) = open_page(test_cx, &fixture.data);
    wait_until(&host, window, |view| !view.loading);
    window.update(|_, cx| {
        let view = host.read(cx).view.clone();
        view.update(cx, |view, cx| {
            assert!(view.bundle.is_some(), "the empty model has loaded");
            assert!(view.shows_empty_import_action());
            view.failed = true;
            cx.notify();
        });
    });
    window.update(|window, cx| window.draw(cx).clear(cx));

    let previous_selection = window.update(|_, cx| host.read(cx).view.read(cx).selection);
    tab_past_update(&host, window);
    window.update(|window, cx| {
        let view = host.read(cx).view.read(cx);
        assert!(view.failed);
        assert!(!view.import_focus.is_focused(window));
        assert!(!host.read(cx).after_view.is_focused(window));
    });
    press_enter(window);
    wait_until(&host, window, |view| !view.loading && !view.failed);
    window.update(|_, cx| {
        let view = host.read(cx).view.read(cx);
        assert_ne!(view.selection, previous_selection, "Tab reached Retry");
        assert!(!view.import_panel.picker_open);
    });

    let previous_selection = window.update(|window, cx| {
        let previous_selection = host.read(cx).view.read(cx).selection;
        let view = host.read(cx).view.clone();
        view.update(cx, |view, cx| {
            view.failed = true;
            view.import_focus.focus(window, cx);
            cx.notify();
        });
        window.draw(cx).clear(cx);
        previous_selection
    });
    window.simulate_keystrokes("shift-tab");
    press_enter(window);
    wait_until(&host, window, |view| !view.loading && !view.failed);
    window.update(|_, cx| {
        let view = host.read(cx).view.read(cx);
        assert_ne!(
            view.selection, previous_selection,
            "Shift-Tab reached Retry"
        );
        assert!(!view.import_panel.picker_open);
    });
}

#[gpui::test]
fn failed_populated_reload_keeps_retry_between_import_and_beliefs(
    test_cx: &mut gpui::TestAppContext,
) {
    let fixture = fixture();
    let (host, window) = open_page(test_cx, &fixture.data);
    wait_until(&host, window, |view| !view.loading);
    window.update(|_, cx| {
        let view = host.read(cx).view.clone();
        view.update(cx, |view, cx| {
            install_one_belief(view);
            view.failed = true;
            cx.notify();
        });
    });
    window.update(|window, cx| window.draw(cx).clear(cx));

    let previous_selection = window.update(|window, cx| {
        let view = host.read(cx).view.clone();
        let previous = view.read(cx).selection;
        view.update(cx, |view, cx| {
            view.list_focus.focus(window, cx);
            cx.notify();
        });
        window.draw(cx).clear(cx);
        previous
    });
    window.simulate_keystrokes("shift-tab");
    press_enter(window);
    wait_until(&host, window, |view| !view.loading && !view.failed);
    window.update(|_, cx| {
        let view = host.read(cx).view.read(cx);
        assert_ne!(
            view.selection, previous_selection,
            "Shift-Tab reaches Retry"
        );
        assert!(!view.import_panel.picker_open);
    });

    let previous_selection = window.update(|window, cx| {
        let view = host.read(cx).view.clone();
        let previous = view.read(cx).selection;
        view.update(cx, |view, cx| {
            install_one_belief(view);
            assert!(view.shows_import_panel());
            view.failed = true;
            view.import_focus.focus(window, cx);
            cx.notify();
        });
        window.draw(cx).clear(cx);
        previous
    });
    window.simulate_keystrokes("tab");
    press_enter(window);
    wait_until(&host, window, |view| !view.loading && !view.failed);
    window.update(|_, cx| {
        let view = host.read(cx).view.read(cx);
        assert_ne!(view.selection, previous_selection, "Tab reaches Retry");
        assert!(!view.import_panel.picker_open);
    });
}

#[gpui::test]
fn tab_skips_unmounted_import_and_leaves_loading_state(test_cx: &mut gpui::TestAppContext) {
    let fixture = fixture();
    let (host, window) = open_page(test_cx, &fixture.data);
    wait_until(&host, window, |view| !view.loading);
    window.update(|_, cx| {
        let view = host.read(cx).view.clone();
        view.update(cx, |view, cx| {
            view.bundle = None;
            view.loading = true;
            view.failed = false;
            cx.notify();
        });
    });
    window.update(|window, cx| window.draw(cx).clear(cx));

    tab_past_update(&host, window);
    window.update(|window, cx| {
        let view = host.read(cx).view.read(cx);
        assert!(!view.import_focus.is_focused(window));
        assert!(
            host.read(cx).after_view.is_focused(window),
            "Tab from Update skips the unmounted Import control during loading"
        );
    });
}
