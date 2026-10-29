//! Mounted event-consumer coverage, not native sidebar acceptance.

use super::*;
use crate::project_home::ProjectHomeSection;
use hull_core::PodId;
use hull_runtime::{CreatePodInput, SetSeatPodInput};

#[gpui::test]
fn mounted_project_events_update_pod_membership_after_move_and_unassign(
    test_cx: &mut gpui::TestAppContext,
) {
    let root = tempfile::tempdir().expect("test data directory");
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("Runtime executor starts");
    let store = Store::open(root.path().join("hull.sqlite")).expect("test Store opens");
    let runtime = Runtime::new(store.clone(), root.path().join("artifacts"), vec![], vec![])
        .expect("Runtime shares the test Store coordinator");
    let (project, _) = open_test_project(&executor, &runtime, root.path(), "Pod events");
    add_test_seat(&executor, &runtime, project, "Builder");
    let seat = store
        .project_roster(project, 100)
        .expect("roster loads")
        .seats[0]
        .id;
    let pods = [(PodId::new(), "Build team"), (PodId::new(), "Review team")];
    for (pod, name) in pods {
        store
            .create_pod(CreatePodInput {
                command_id: CommandId::new(),
                project,
                pod,
                name: name.into(),
                actor: Actor::User,
            })
            .expect("pod is persisted through the production Store API");
    }
    let last_ack = executor
        .block_on(runtime.events_after(project, EventCursor::ZERO))
        .expect("initial cursor loads")
        .next_cursor;
    let data = runtime_data(runtime.clone(), &executor, project, "Pod events");
    let (applied_tx, applied_rx) = mpsc::channel();
    data.observe_event_apply_for_test(applied_tx);
    test_cx.update(gpui_kit::init);
    let (harness, window) = test_cx.add_window_view(shell_harness_view);
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell.runtime_data = Some(data.clone());
            shell.project_event_generation = 9;
            shell.project_home = Some(crate::project_home::ProjectHomeModel::new(
                ProjectSelection::new(project, CommandId::new()),
                "Pod events",
            ));
            shell.start_project_event_consumer(data.clone(), last_ack, 9, cx);
        });
    });

    // Each real commit must propagate before the next mutation. A final-state-only assertion
    // would miss a dropped move event or a stale assignment surviving the unassign event.
    for membership in [Some(pods[0].0), Some(pods[1].0), None] {
        let receipt = store
            .set_seat_pod(SetSeatPodInput {
                command_id: CommandId::new(),
                project,
                seat,
                pod: membership,
                actor: Actor::User,
            })
            .expect("membership change commits");
        assert!(receive_with_window(&applied_rx, || pump_runtime_window(
            &executor, window
        )));
        window.update(|_, cx| {
            let shell = harness.read(cx).shell.read(cx);
            assert_mounted_membership(shell, seat, membership, &pods);
            assert_eq!(
                shell
                    .project_event_progress
                    .resume_cursor(EventCursor::ZERO),
                receipt
                    .last_cursor
                    .expect("changed membership emits a durable event"),
            );
        });
    }
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, _| shell.reset_project_event_consumer());
    });
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .expect("Runtime drains after pod event projection");
}

fn assert_mounted_membership(
    shell: &super::super::super::AppShell,
    seat: SeatId,
    membership: Option<PodId>,
    expected_pods: &[(PodId, &str)],
) {
    let home = shell
        .project_home
        .as_ref()
        .expect("project remains mounted");
    let ProjectHomeSection::Ready(pods) = &home.pods else {
        panic!("confirmed pod names must load with the membership event");
    };
    assert_eq!(
        pods.iter()
            .map(|pod| (pod.id, pod.name.as_str()))
            .collect::<Vec<_>>(),
        expected_pods,
    );
    let ProjectHomeSection::Ready(seats) = &home.seats else {
        panic!("confirmed sidebar seat membership must load");
    };
    let matching = seats
        .iter()
        .filter(|item| item.view.seat == seat)
        .collect::<Vec<_>>();
    assert_eq!(matching.len(), 1, "moving a seat must not duplicate it");
    assert_eq!(matching[0].pod, membership);
    assert_eq!(
        shell
            .snapshot
            .seats
            .iter()
            .filter(|item| item.id == seat.to_string())
            .count(),
        1,
        "the same stable seat remains in the sidebar roster",
    );
}
