use super::presentation::compaction_summary_scroll_handoff;
use super::{
    LoadedTranscriptRun, OlderRunLoadState, TranscriptHistoryLoadState, TranscriptPageLoadState,
    TranscriptRow, TranscriptRowKind, TranscriptView,
};
use crate::{seat_view::SeatViewTarget, shell::runtime_data::RuntimeProjectData};
use gpui::px;
use hull_core::{
    CommandId, ContentBlock, Message, MessageId, ProjectId, Role, RunId, SeatId, TaskId,
};
use hull_runtime::{Runtime, RuntimeCommand, SeatTranscriptRun, Store};

fn seed_loaded_transcript(
    view: &mut TranscriptView,
    current_run: RunId,
    older_run: RunId,
    task: TaskId,
) {
    view.error = None;
    view.run = Some(current_run);
    view.history_lookup_allowed = true;
    view.history_load_state = TranscriptHistoryLoadState::Loaded;
    view.run_descriptors = vec![
        SeatTranscriptRun {
            run: older_run,
            task,
            user_messages: vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Older prompt".into(),
                }],
            )],
        },
        SeatTranscriptRun {
            run: current_run,
            task: TaskId::new(),
            user_messages: vec![],
        },
    ];
    view.loaded_runs = vec![LoadedTranscriptRun {
        metadata: view.run_descriptors[1].clone(),
        descriptor_index: 1,
        next_cursor: None,
        page_load_state: TranscriptPageLoadState::Loaded,
    }];
    view.next_older_run_index = 0;
    view.rows = vec![TranscriptRow {
        run: current_run,
        kind: TranscriptRowKind::Prompt {
            task: TaskId::new(),
            index: 0,
            message: Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Current prompt".into(),
                }],
            ),
        },
    }];
    view.list.reset(view.rows.len());
}

#[test]
fn saved_summary_wheel_forwards_only_unconsumed_motion_to_transcript() {
    let max = px(100.);
    assert_eq!(
        compaction_summary_scroll_handoff(px(-60.), max, px(-20.)),
        (px(-60.), px(0.))
    );
    assert_eq!(
        compaction_summary_scroll_handoff(px(-110.), max, px(-20.)),
        (px(-100.), px(-10.))
    );
    assert_eq!(
        compaction_summary_scroll_handoff(px(-120.), max, px(-20.)),
        (px(-100.), px(-20.))
    );
    assert_eq!(
        compaction_summary_scroll_handoff(px(20.), max, px(20.)),
        (px(0.), px(20.))
    );
    assert_eq!(
        compaction_summary_scroll_handoff(px(-20.), px(0.), px(-20.)),
        (px(0.), px(-20.))
    );
}

#[gpui::test]
fn older_run_scroll_defers_list_splice(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let directory = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat_id = SeatId::new();
    let store = Store::open(directory.path().join("scroll.sqlite")).unwrap();
    let runtime = Runtime::new(store, directory.path().join("artifacts"), vec![], vec![]).unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Scroll test".into(),
            root: None,
        }))
        .unwrap();
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat: seat_id,
            name: "Builder".into(),
            role: "implementer".into(),
        }))
        .unwrap();
    let seat = executor
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap()
        .seats
        .into_iter()
        .next()
        .unwrap();
    let data =
        RuntimeProjectData::for_test(runtime, executor.handle().clone(), project, "Scroll test");
    // Keep the constructor from starting a history request. Enable only synthetic loaded history.
    let target = SeatViewTarget {
        project: ProjectId::new(),
        seat: seat_id,
        epoch: 1,
    };
    let current_run = RunId::new();
    let older_run = RunId::new();
    let task = TaskId::new();
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        let mut view = TranscriptView::new(data, target, seat, window, cx);
        seed_loaded_transcript(&mut view, current_run, older_run, task);
        view
    });

    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let scroll_position = window.update(|window, _| window.bounds().center());
    let scroll_event = gpui::ScrollWheelEvent {
        position: scroll_position,
        delta: gpui::ScrollDelta::Lines(gpui::point(0.0, 1.0)),
        ..Default::default()
    };
    window.update(|window, cx| {
        window.dispatch_event(gpui::InputEvent::to_platform_input(scroll_event), cx);
    });

    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(
            view.older_run_load_state,
            OlderRunLoadState::Loading(older_run)
        );
        assert!(
            view.loaded_runs
                .iter()
                .any(|loaded| loaded.metadata.run == older_run),
            "scroll should insert the available older run"
        );
    });
}
