//! Keyboard recovery on the empty and failed states: Tab from Update must
//! reach the control the body actually draws (Retry or Import), never a
//! belief list that is not on screen.

use super::{BeliefRowId, EvidencePageState, ImportPanelState, ModelScope, UserModelView};
use crate::shell::runtime_data::RuntimeProjectData;
use gpui::{
    Entity, FocusHandle, IntoElement, KeyDownEvent, KeyUpEvent, Keystroke, Render,
    VisualTestContext, Window, div, prelude::*,
};
use hull_core::{
    Actor, AttemptId, BeliefUncertainty, ConditionalBelief, ConditionalBeliefInput, ContentHash,
    EvidenceEpisode, EvidenceEpisodeId, EvidenceEpisodeInput, EvidenceTrust, ModelDimension,
    ModelRevision, ModelSourceId, ProjectRelativePath, RunId, SourceRevision, Timestamp,
    UserModelRevision, UserModelRevisionId, UserModelRevisionInput,
};
use hull_runtime::EvidencePageCursor;
use hull_runtime::IMPORT_FILE_WINDOW_SIZE;

const SHOW_ALL_BELIEF_INDEX: usize = 12;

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

fn decision_files(fixture: &Fixture, count: usize) -> Vec<std::path::PathBuf> {
    (0..count)
        .map(|index| {
            let path = fixture
                .root
                .path()
                .join(format!("decision-{index}.jsonl"));
            std::fs::write(
                &path,
                format!(
                    r#"{{"schema_version":1,"decision_id":"test-{index}","situation":"Decision {index}","options":["first","second"],"selection_or_correction":"first"}}"#
                ),
            )
            .expect("write local import fixture");
            path
        })
        .collect()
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

fn install_show_all_belief(view: &mut UserModelView) -> BeliefRowId {
    const SUPPORT_COUNT: usize = 8;
    const COUNTEREXAMPLE_COUNT: usize = 8;
    const EVIDENCE_COUNT: usize = SUPPORT_COUNT + COUNTEREXAMPLE_COUNT;
    let scope = view.scope.clone();
    let source = ModelSourceId::new();
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("notes/show-all-test.md").expect("valid relative path"),
        ContentHash::sha256(b"show all test evidence"),
    );
    let timestamp = Timestamp::now();
    let evidence_ids = (0..EVIDENCE_COUNT)
        .map(|_| EvidenceEpisodeId::new())
        .collect::<Vec<_>>();
    let episodes = evidence_ids
        .iter()
        .enumerate()
        .map(|(index, id)| {
            EvidenceEpisode::new(EvidenceEpisodeInput {
                id: *id,
                source,
                source_revision: source_revision.clone(),
                origin_event: None,
                dedup_key: format!("show-all-{index}"),
                scope: scope.clone(),
                actor: Actor::User,
                trust: EvidenceTrust::ObservedUserChoice,
                situation: format!("Project decision {index}"),
                options: vec!["Option A".into(), "Option B".into()],
                selection_or_correction: format!("Choice {index}"),
                rationale: Some(format!("A detailed reason for choice {index}")),
                supersedes: None,
                occurred_at: Some(timestamp),
                recorded_at: timestamp,
            })
            .expect("valid test episode")
        })
        .collect();
    let belief = ConditionalBelief::new(ConditionalBeliefInput {
        dimension: ModelDimension::Priorities,
        condition: "When choosing a project direction".into(),
        belief: "Prefer a concrete next step".into(),
        supporting: evidence_ids[..SUPPORT_COUNT].to_vec(),
        counterexamples: evidence_ids[SUPPORT_COUNT..].to_vec(),
        uncertainty: BeliefUncertainty::Supported,
    })
    .expect("valid test belief");
    let row_id = BeliefRowId::from_belief(&belief);
    let mut beliefs = (0..36)
        .map(|index| {
            ConditionalBelief::new(ConditionalBeliefInput {
                dimension: ModelDimension::Priorities,
                condition: format!("When answering preceding question {index}"),
                belief: format!("Prefer a concrete next step for preceding question {index}"),
                supporting: vec![EvidenceEpisodeId::new()],
                counterexamples: Vec::new(),
                uncertainty: BeliefUncertainty::Supported,
            })
            .expect("valid preceding test belief")
        })
        .collect::<Vec<_>>();
    beliefs.insert(SHOW_ALL_BELIEF_INDEX, belief);
    let bundle = view.bundle.as_mut().expect("loaded model");
    bundle.evidence.episodes = episodes;
    let snapshot = &bundle.snapshot;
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
        committed_at: timestamp,
    })
    .expect("valid test revision");
    bundle.snapshot.active_revision = Some(revision);
    view.selected_belief = Some(row_id.clone());
    view.expanded_belief = Some(row_id.clone());
    view.pending_belief_reveal.set(false);
    row_id
}

#[gpui::test]
fn tab_into_show_all_reveals_once_and_keeps_manual_scroll_while_focused(
    test_cx: &mut gpui::TestAppContext,
) {
    let fixture = fixture();
    let (host, window) = open_page(test_cx, &fixture.data);
    wait_until(&host, window, |view| !view.loading);

    let row_id = window.update(|window, cx| {
        let view = host.read(cx).view.clone();
        let row_id = view.update(cx, |view, cx| {
            let row_id = install_show_all_belief(view);
            view.list_focus.focus(window, cx);
            cx.notify();
            row_id
        });
        window.draw(cx).clear(cx);
        view.update(cx, |view, _| {
            let max_offset = view.scroll_handle.max_offset();
            view.scroll_handle
                .set_offset(gpui::point(gpui::px(0.0), -max_offset.y));
        });
        window.draw(cx).clear(cx);
        row_id
    });

    let viewport = window
        .debug_bounds("learned-scroll-viewport")
        .expect("Learned scroll viewport is rendered");
    let show_all_bounds_before_tab = window
        .debug_bounds("learned-show-all-12")
        .expect("Show all control is rendered");
    assert!(
        show_all_bounds_before_tab.origin.y < viewport.origin.y
            || show_all_bounds_before_tab.origin.y + show_all_bounds_before_tab.size.height
                > viewport.origin.y + viewport.size.height,
        "Show all starts outside the visible viewport"
    );

    window.simulate_keystrokes("tab");
    window.update(|window, cx| {
        let focused = {
            let view = host.read(cx).view.read(cx);
            let button_focus = view
                .show_all_focus
                .borrow()
                .as_ref()
                .filter(|(focused_row, _)| focused_row == &row_id)
                .map(|(_, focus)| focus.clone())
                .expect("expanded evidence renders its Show all control");
            button_focus.is_focused(window)
        };
        assert!(focused, "Tab focuses Show all");
        window.draw(cx).clear(cx);
    });
    window.run_until_parked();
    assert!(!window.update(|_, cx| { host.read(cx).view.read(cx).pending_show_all_reveal.get() }));
    let show_all_bounds_after_tab = window
        .debug_bounds("learned-show-all-12")
        .expect("Show all control remains rendered");
    assert!(
        show_all_bounds_after_tab.origin.y >= viewport.origin.y
            && show_all_bounds_after_tab.origin.y + show_all_bounds_after_tab.size.height
                <= viewport.origin.y + viewport.size.height,
        "Tab-triggered prepaint brings Show all into the viewport"
    );
    assert_show_all_click_keeps_focus(&host, window, &row_id, &show_all_bounds_after_tab);
    assert_manual_scroll_is_not_overridden(&host, window, &viewport);
}

fn assert_show_all_click_keeps_focus(
    host: &Entity<PageHost>,
    window: &mut VisualTestContext,
    row_id: &BeliefRowId,
    show_all_button: &gpui::Bounds<gpui::Pixels>,
) {
    let show_all_position = gpui::point(
        show_all_button.origin.x + gpui::px(48.0),
        show_all_button.origin.y + show_all_button.size.height / 2.0,
    );
    window.update(|window, cx| {
        window.dispatch_event(
            gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                button: gpui::MouseButton::Left,
                position: show_all_position,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        window.dispatch_event(
            gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                button: gpui::MouseButton::Left,
                position: show_all_position,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        window.draw(cx).clear(cx);
    });
    window.run_until_parked();
    window.update(|window, cx| {
        let (show_all, focused) = {
            let view = host.read(cx).view.read(cx);
            let button_focus = view
                .show_all_focus
                .borrow()
                .as_ref()
                .map(|(_, focus)| focus.clone())
                .expect("Show fewer remains available");
            (
                view.show_all_evidence.as_ref() == Some(row_id),
                button_focus.is_focused(window),
            )
        };
        assert!(show_all);
        assert!(focused);
        window.draw(cx).clear(cx);
    });
}

fn assert_manual_scroll_is_not_overridden(
    host: &Entity<PageHost>,
    window: &mut VisualTestContext,
    viewport: &gpui::Bounds<gpui::Pixels>,
) {
    let scroll_position = gpui::point(
        viewport.origin.x + viewport.size.width / 2.0,
        viewport.origin.y + viewport.size.height / 2.0,
    );
    let before_scroll = window.update(|_, cx| host.read(cx).view.read(cx).scroll_handle.offset());
    window.simulate_event(gpui::ScrollWheelEvent {
        position: scroll_position,
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(-400.0))),
        modifiers: gpui::Modifiers::default(),
        touch_phase: gpui::TouchPhase::Moved,
    });
    window.run_until_parked();
    let manually_scrolled =
        window.update(|_, cx| host.read(cx).view.read(cx).scroll_handle.offset());
    assert_ne!(
        manually_scrolled, before_scroll,
        "wheel input changes the scroll offset"
    );

    window.update(|window, cx| window.draw(cx).clear(cx));
    window.run_until_parked();
    let after_followup_prepaint =
        window.update(|_, cx| host.read(cx).view.read(cx).scroll_handle.offset());
    window.update(|window, cx| {
        let view = host.read(cx).view.read(cx);
        let button_focus = view
            .show_all_focus
            .borrow()
            .as_ref()
            .map(|(_, focus)| focus.clone())
            .expect("Show fewer remains rendered");
        assert!(button_focus.is_focused(window));
    });
    assert_eq!(after_followup_prepaint, manually_scrolled);
}

#[gpui::test]
fn clicking_show_all_does_not_trigger_a_keyboard_scroll_reveal(test_cx: &mut gpui::TestAppContext) {
    let fixture = fixture();
    let (host, window) = open_page(test_cx, &fixture.data);
    wait_until(&host, window, |view| !view.loading);

    window.update(|window, cx| {
        let view = host.read(cx).view.clone();
        view.update(cx, |view, cx| {
            install_show_all_belief(view);
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });

    let viewport = window
        .debug_bounds("learned-scroll-viewport")
        .expect("Learned scroll viewport is rendered");
    let show_all = window
        .debug_bounds("learned-show-all-12")
        .expect("Show all control is rendered");
    let inset = gpui::px(crate::theme::spacing::XS);
    let visible_bottom = viewport.origin.y + viewport.size.height - inset;
    window.update(|window, cx| {
        let view = host.read(cx).view.clone();
        view.update(cx, |view, _| {
            let offset = view.scroll_handle.offset();
            let max_offset = view.scroll_handle.max_offset();
            let delta = if show_all.origin.y < viewport.origin.y + inset {
                viewport.origin.y + inset - show_all.origin.y
            } else if show_all.origin.y + show_all.size.height > visible_bottom {
                visible_bottom - show_all.origin.y - show_all.size.height
            } else {
                gpui::px(0.)
            };
            view.scroll_handle.set_offset(gpui::point(
                offset.x,
                (offset.y + delta).clamp(-max_offset.y, gpui::px(0.)),
            ));
        });
        window.draw(cx).clear(cx);
    });
    window.run_until_parked();

    let viewport = window
        .debug_bounds("learned-scroll-viewport")
        .expect("Learned scroll viewport remains rendered");
    let show_all = window
        .debug_bounds("learned-show-all-12")
        .expect("Show all control is visible for the mouse click");
    assert!(show_all.origin.y >= viewport.origin.y + inset);
    assert!(
        show_all.origin.y + show_all.size.height
            <= viewport.origin.y + viewport.size.height - inset
    );
    let click = gpui::point(
        show_all.origin.x + gpui::px(48.),
        show_all.origin.y + show_all.size.height / 2.,
    );
    let before_click = window.update(|_, cx| host.read(cx).view.read(cx).scroll_handle.offset());
    window.update(|window, cx| {
        window.dispatch_event(
            gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                button: gpui::MouseButton::Left,
                position: click,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        window.dispatch_event(
            gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                button: gpui::MouseButton::Left,
                position: click,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        window.draw(cx).clear(cx);
    });
    window.run_until_parked();
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.run_until_parked();

    let view = window.update(|_, cx| host.read(cx).view.clone());
    let (show_all, pending_reveal, after_click) = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.show_all_evidence.is_some(),
            view.pending_show_all_reveal.get(),
            view.scroll_handle.offset(),
        )
    });
    assert!(show_all, "mouse click expands all evidence");
    assert!(
        !pending_reveal,
        "mouse click does not request a focus reveal"
    );
    assert_eq!(
        after_click, before_click,
        "mouse click does not move the viewport"
    );
}

#[gpui::test]
fn keyboard_navigation_keeps_the_selected_belief_inside_the_scroll_viewport(
    test_cx: &mut gpui::TestAppContext,
) {
    const ROW_COUNT: usize = 36;

    let fixture = fixture();
    let (host, window) = open_page(test_cx, &fixture.data);
    wait_until(&host, window, |view| !view.loading);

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
    let inset = gpui::px(crate::theme::spacing::XS);
    assert!(
        selected.origin.y >= viewport.origin.y + inset
            && selected.origin.y + selected.size.height
                <= viewport.origin.y + viewport.size.height - inset,
        "keyboard-selected belief row must be visible with focus-ring clearance; viewport={viewport:?}, selected={selected:?}, scroll_offset={scroll_offset:?}, scroll_max={scroll_max:?}"
    );
}

#[gpui::test]
fn keyboard_reveal_keeps_the_header_of_an_oversized_expanded_belief_visible(
    test_cx: &mut gpui::TestAppContext,
) {
    let fixture = fixture();
    let (host, window) = open_page(test_cx, &fixture.data);
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(700.)));
    wait_until(&host, window, |view| !view.loading);

    let row_id = window.update(|window, cx| {
        let view = host.read(cx).view.clone();
        let row_id = view.update(cx, |view, cx| {
            let row_id = install_show_all_belief(view);
            view.show_all_evidence = Some(row_id.clone());
            view.selected_belief = Some(
                view.belief_rows()
                    .get(SHOW_ALL_BELIEF_INDEX - 1)
                    .cloned()
                    .expect("preceding belief row"),
            );
            view.list_focus.focus(window, cx);
            cx.notify();
            row_id
        });
        window.draw(cx).clear(cx);
        row_id
    });

    let viewport = window
        .debug_bounds("learned-scroll-viewport")
        .expect("Learned scroll viewport is rendered at 700pt");
    let row = window
        .debug_bounds("learned-belief-row-12")
        .expect("expanded belief row is rendered");
    assert!(
        row.size.height > viewport.size.height,
        "fixture row exceeds viewport"
    );

    window.update(|window, cx| {
        let view = host.read(cx).view.clone();
        view.update(cx, |view, _| {
            let offset = view.scroll_handle.offset();
            let max_offset = view.scroll_handle.max_offset();
            let target_top = view.scroll_handle.bounds().origin.y + gpui::px(20.);
            let delta = target_top - row.origin.y;
            view.scroll_handle.set_offset(gpui::point(
                offset.x,
                (offset.y + delta).clamp(-max_offset.y, gpui::px(0.)),
            ));
        });
        window.draw(cx).clear(cx);
    });
    window.run_until_parked();

    let row_before_reveal = window
        .debug_bounds("learned-belief-row-12")
        .expect("expanded belief remains rendered");
    let scroll_viewport_before_reveal = window.update(|_, cx| {
        let view = host.read(cx).view.clone();
        view.read(cx).scroll_handle.bounds()
    });
    let inset = gpui::px(crate::theme::spacing::XS);
    assert!(row_before_reveal.origin.y >= scroll_viewport_before_reveal.origin.y + inset);
    assert!(row_before_reveal.origin.y < scroll_viewport_before_reveal.origin.y + gpui::px(30.));

    window.simulate_keystrokes("down");
    window.run_until_parked();
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.run_until_parked();
    let selected_belief =
        window.update(|_, cx| host.read(cx).view.read(cx).selected_belief.clone());
    assert_eq!(
        selected_belief,
        Some(row_id),
        "Down selects the expanded row"
    );

    let viewport = window
        .debug_bounds("learned-scroll-viewport")
        .expect("Learned scroll viewport remains rendered");
    let scroll_viewport_after_reveal = window.update(|_, cx| {
        let view = host.read(cx).view.clone();
        view.read(cx).scroll_handle.bounds()
    });
    let row_after_reveal = window
        .debug_bounds("learned-belief-row-12")
        .expect("keyboard-revealed belief remains rendered");
    let header_after_reveal = window
        .debug_bounds("learned-belief-header-12")
        .expect("keyboard-revealed belief header remains rendered");
    assert!(row_after_reveal.size.height > viewport.size.height);
    assert!(
        header_after_reveal.origin.y >= scroll_viewport_after_reveal.origin.y + inset
            && header_after_reveal.origin.y
                <= scroll_viewport_after_reveal.origin.y + inset + gpui::px(1.)
            && header_after_reveal.origin.y + header_after_reveal.size.height
                <= scroll_viewport_after_reveal.origin.y + scroll_viewport_after_reveal.size.height
                    - inset,
        "oversized row header stays at the inset and visible in the tracked scroll viewport; viewport={viewport:?}, row={row_after_reveal:?}, header={header_after_reveal:?}, tracked_viewport={scroll_viewport_after_reveal:?}"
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
fn multi_file_import_pages_keep_selections_across_navigation(test_cx: &mut gpui::TestAppContext) {
    let fixture = fixture();
    let paths = decision_files(&fixture, IMPORT_FILE_WINDOW_SIZE.saturating_add(1));
    let (host, window) = open_page(test_cx, &fixture.data);
    wait_until(&host, window, |view| !view.loading);

    window.update(|_, cx| {
        let view = host.read(cx).view.clone();
        view.update(cx, |view, cx| {
            view.import_panel.paths = paths.clone();
            view.preview_import_page(0, cx);
        });
    });
    wait_until(&host, window, |view| {
        !view.import_panel.loading && view.import_panel.preview.is_some()
    });

    window.update(|_, cx| {
        let view = host.read(cx).view.clone();
        view.update(cx, |view, cx| {
            let preview = view
                .import_panel
                .preview
                .as_ref()
                .expect("first page preview");
            assert_eq!(view.import_panel.paths, paths);
            assert_eq!(view.import_panel.page_index, 0);
            assert_eq!(preview.sources().len(), IMPORT_FILE_WINDOW_SIZE);
            assert_eq!(
                preview.sources()[0].candidates()[0].situation(),
                "Decision 0"
            );
            assert_eq!(
                preview.sources()[IMPORT_FILE_WINDOW_SIZE - 1].candidates()[0].situation(),
                format!("Decision {}", IMPORT_FILE_WINDOW_SIZE - 1)
            );
            let candidate_id = preview.sources()[0].candidates()[0].id().to_owned();
            view.toggle_import_candidate(0, candidate_id.clone(), cx);
            view.select_all_import_candidates(cx);
            assert_eq!(view.import_panel.selected.len(), IMPORT_FILE_WINDOW_SIZE);
            assert_eq!(view.import_panel.adoption_pages.len(), 1);
            view.preview_import_page(1, cx);
        });
    });
    wait_until(&host, window, |view| {
        !view.import_panel.loading
            && view.import_panel.preview.is_some()
            && view.import_panel.page_index == 1
    });

    window.update(|_, cx| {
        let view = host.read(cx).view.clone();
        view.update(cx, |view, cx| {
            let preview = view
                .import_panel
                .preview
                .as_ref()
                .expect("last page preview");
            assert_eq!(view.import_panel.paths, paths);
            assert_eq!(view.import_panel.page_index, 1);
            assert_eq!(preview.sources().len(), 1);
            assert_eq!(
                preview.sources()[0].candidates()[0].situation(),
                format!("Decision {IMPORT_FILE_WINDOW_SIZE}")
            );
            assert_eq!(view.import_panel.selected.len(), IMPORT_FILE_WINDOW_SIZE);
            let candidate_id = preview.sources()[0].candidates()[0].id().to_owned();
            view.toggle_import_candidate(IMPORT_FILE_WINDOW_SIZE, candidate_id, cx);
            assert_eq!(
                view.import_panel.selected.len(),
                IMPORT_FILE_WINDOW_SIZE + 1
            );
            assert_eq!(view.import_panel.adoption_pages.len(), 2);
            view.preview_import_page(0, cx);
        });
    });
    wait_until(&host, window, |view| {
        !view.import_panel.loading
            && view.import_panel.preview.is_some()
            && view.import_panel.page_index == 0
    });
    window.update(|_, cx| {
        let view = host.read(cx).view.read(cx);
        assert_eq!(
            view.import_panel.selected.len(),
            IMPORT_FILE_WINDOW_SIZE + 1
        );
        assert_eq!(view.import_panel.adoption_pages.len(), 2);
    });
}

#[gpui::test]
fn five_file_import_preview_retains_selection_and_adoption_flow(
    test_cx: &mut gpui::TestAppContext,
) {
    let fixture = fixture();
    let paths = decision_files(&fixture, IMPORT_FILE_WINDOW_SIZE);
    let (host, window) = open_page(test_cx, &fixture.data);
    wait_until(&host, window, |view| !view.loading);
    window.update(|_, cx| {
        let view = host.read(cx).view.clone();
        view.update(cx, |view, cx| {
            view.import_panel.paths = paths.clone();
            view.preview_import_page(0, cx);
        });
    });
    wait_until(&host, window, |view| {
        !view.import_panel.loading && view.import_panel.preview.is_some()
    });
    window.update(|_, cx| {
        let view = host.read(cx).view.clone();
        view.update(cx, |view, cx| {
            let preview = view
                .import_panel
                .preview
                .as_ref()
                .expect("five-file preview");
            assert_eq!(view.import_panel.paths, paths);
            assert_eq!(preview.sources().len(), IMPORT_FILE_WINDOW_SIZE);
            let candidate_id = preview.sources()[0].candidates()[0].id().to_owned();
            view.toggle_import_candidate(0, candidate_id, cx);
            assert_eq!(view.import_panel.selected.len(), 1);
            view.select_all_import_candidates(cx);
            assert_eq!(view.import_panel.selected.len(), IMPORT_FILE_WINDOW_SIZE);
        });
    });
}

#[gpui::test]
fn failed_multi_file_preview_can_retry_the_reached_page(test_cx: &mut gpui::TestAppContext) {
    let fixture = fixture();
    let paths = decision_files(&fixture, IMPORT_FILE_WINDOW_SIZE.saturating_add(1));
    let (host, window) = open_page(test_cx, &fixture.data);
    wait_until(&host, window, |view| !view.loading);

    window.update(|_, cx| {
        let view = host.read(cx).view.clone();
        view.update(cx, |view, cx| {
            view.import_panel.paths = paths.clone();
            view.preview_import_page(0, cx);
        });
    });
    wait_until(&host, window, |view| {
        !view.import_panel.loading
            && view.import_panel.preview.is_some()
            && view.import_panel.page_index == 0
    });

    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let next_page = window
        .debug_bounds("user-model-import-next-page")
        .expect("first page shows navigation to the next page");
    window.simulate_click(next_page.center(), gpui::Modifiers::default());
    wait_until(&host, window, |view| {
        !view.import_panel.loading
            && view.import_panel.preview.is_some()
            && view.import_panel.page_index == 1
    });

    window.update(|_, cx| {
        let view = host.read(cx).view.clone();
        view.update(cx, |view, cx| {
            view.import_panel.preview = None;
            view.import_panel.error = Some("Could not preview this page. Try again.".into());
            cx.notify();
        });
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let previous_page = window
        .debug_bounds("user-model-import-previous-page")
        .expect("navigation remains available after a page error");
    window
        .debug_bounds("user-model-import-retry-page")
        .expect("failed page has a retry action");
    window.simulate_click(previous_page.center(), gpui::Modifiers::default());
    wait_until(&host, window, |view| {
        !view.import_panel.loading
            && view.import_panel.preview.is_some()
            && view.import_panel.page_index == 0
    });

    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let next_page = window
        .debug_bounds("user-model-import-next-page")
        .expect("the previous-page control returns to the first page");
    window.simulate_click(next_page.center(), gpui::Modifiers::default());
    wait_until(&host, window, |view| {
        !view.import_panel.loading
            && view.import_panel.preview.is_some()
            && view.import_panel.page_index == 1
    });

    // Runtime file-read and parse failures are per-source preview results. Inject the
    // view's whole-page error state here so the same live Runtime can still verify retry.
    window.update(|_, cx| {
        let view = host.read(cx).view.clone();
        view.update(cx, |view, cx| {
            view.import_panel.preview = None;
            view.import_panel.error = Some("Could not preview this page. Try again.".into());
            cx.notify();
        });
    });

    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let retry_page = window
        .debug_bounds("user-model-import-retry-page")
        .expect("failed page has a retry action");
    window.update(|_, cx| {
        let view = host.read(cx).view.read(cx);
        assert_eq!(view.import_panel.paths, paths);
        assert_eq!(view.import_panel.page_index, 1);
        assert!(view.import_panel.preview.is_none());
        assert!(view.import_panel.error.is_some());
    });
    window.simulate_click(retry_page.center(), gpui::Modifiers::default());
    wait_until(&host, window, |view| {
        !view.import_panel.loading
            && view.import_panel.preview.is_some()
            && view.import_panel.page_index == 1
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

#[gpui::test]
fn evidence_continuation_loads_an_empty_page_and_hides_when_exhausted(
    test_cx: &mut gpui::TestAppContext,
) {
    let fixture = fixture();
    let (host, window) = open_page(test_cx, &fixture.data);
    wait_until(&host, window, |view| !view.loading);
    let view = window.update(|_, cx| host.read(cx).view.clone());
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            install_show_all_belief(view);
            let scope = view.scope.clone();
            let bundle = view.bundle.as_mut().expect("loaded user model");
            bundle.evidence.episodes.clear();
            bundle.evidence.next = Some(EvidencePageCursor {
                model: bundle.snapshot.model,
                scope,
                high_water: bundle.evidence.high_water,
                after: None,
            });
            cx.notify();
        });
        window.draw(cx).clear(cx);
        view.update(cx, |view, _| {
            let max_offset = view.scroll_handle.max_offset();
            view.scroll_handle
                .set_offset(gpui::point(gpui::px(0.0), -max_offset.y));
        });
        window.draw(cx).clear(cx);
    });
    window.run_until_parked();
    assert!(
        window
            .debug_bounds("user-model-evidence-next-button")
            .is_some()
    );

    window.update(|_, cx| {
        view.update(cx, UserModelView::load_more_evidence);
    });

    wait_until(&host, window, |view| {
        view.evidence_page != EvidencePageState::Loading
            && view
                .bundle
                .as_ref()
                .is_some_and(|bundle| bundle.evidence.next.is_none())
    });

    window.update(|_, cx| {
        let view = view.read(cx);
        assert_ne!(view.evidence_page, EvidencePageState::Failed);
        let evidence = &view.bundle.as_ref().expect("loaded user model").evidence;
        assert_eq!(evidence.episodes, Vec::new());
        assert!(evidence.next.is_none());
    });
    assert!(
        window
            .debug_bounds("user-model-evidence-next-anchor")
            .is_none()
    );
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
