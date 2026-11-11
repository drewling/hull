use super::ProjectEventProgress;
use crate::shell::ProjectSelection;
use crate::sidebar::PROJECT_PAGE_SIZE;
use gpui::{AppContext as _, IntoElement, ParentElement, Render, Styled};
use hull_core::{
    Actor, AggregateId, BlockedWorkContext, CommandId, DecisionId, DecisionOption,
    DecisionOptionId, DecisionOrigin, DecisionQuestionKind, DecisionRequest, DecisionResponseKind,
    DecisionRevision, DecisionRouteHop, DecisionSnapshot, DecisionState, DecisionUrgency,
    DomainEvent, EventCursor, EventEnvelope, EventId, JournalScope, ProjectId, Scope, SeatId,
    Timestamp,
};
use hull_runtime::{Runtime, RuntimeCommand, ShutdownMode, Store};
use std::time::{Duration, Instant};

#[test]
fn notification_tag_names_the_project_and_decision_to_open() {
    let (project, decision) = (ProjectId::new(), DecisionId::new());
    let tag = format!("hull-decision-{project}-{decision}");
    assert_eq!(
        super::parse_decision_notification_tag(&tag),
        Some((project, decision))
    );
    assert_eq!(super::parse_decision_notification_tag("other"), None);
}
struct EventConsumerHarness {
    shell: gpui::Entity<super::super::AppShell>,
}

impl Render for EventConsumerHarness {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        gpui::div().size_full().child(self.shell.clone())
    }
}

fn open_test_project(
    executor: &tokio::runtime::Runtime,
    runtime: &Runtime,
    root: &std::path::Path,
    name: &str,
) -> (ProjectId, EventCursor) {
    let project = ProjectId::new();
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: name.to_owned(),
            root: root.to_path_buf(),
        }))
        .expect("project is created in the Runtime");
    let cursor = executor
        .block_on(runtime.events_after(project, EventCursor::ZERO))
        .expect("initial journal cursor loads")
        .next_cursor;
    (project, cursor)
}

fn create_routed_decision(
    executor: &tokio::runtime::Runtime,
    runtime: &Runtime,
    project: ProjectId,
    name: &str,
) -> DecisionId {
    let requester = SeatId::new();
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat: requester,
            name: format!("{name} requester"),
            role: "worker".to_owned(),
        }))
        .expect("decision requester is created");

    let task = hull_core::TaskId::new();
    let obligation = hull_core::QueueItemId::new();
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateWork {
            input: hull_runtime::CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: Scope::new(project, None, None).expect("project scope is valid"),
                title: name.to_owned(),
                outcome: "The question is answered".to_owned(),
                done_condition: "The selected option is recorded".to_owned(),
                first_obligation: obligation,
                owner: requester,
                source_revision: None,
            },
        }))
        .expect("decision work is created");

    let now = Timestamp::now();
    let mut request = match inbox_decision_event(project).event {
        DomainEvent::DecisionCreated { snapshot } => snapshot.request,
        _ => unreachable!("decision fixture has a create event"),
    };
    request.created_at = now;
    request.origin = DecisionOrigin {
        task: Some(task),
        obligation: Some(obligation),
        requester,
    };
    request.route = vec![
        DecisionRouteHop {
            holder: Actor::Seat(requester),
            entered_at: now,
            state: hull_core::DecisionHopState::Current,
        },
        DecisionRouteHop {
            holder: Actor::User,
            entered_at: now,
            state: hull_core::DecisionHopState::Waiting,
        },
    ];
    request.current_hop = Some(0);
    let decision = request.id;
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateDecision(
            hull_runtime::CreateDecisionInput {
                command_id: CommandId::new(),
                actor: Actor::Seat(requester),
                owner: requester,
                request,
            },
        )))
        .expect("decision is created in Runtime");
    executor
        .block_on(runtime.submit(RuntimeCommand::AdvanceDecisionRoute(
            hull_runtime::AdvanceDecisionRouteInput {
                command_id: CommandId::new(),
                decision,
                expected_revision: DecisionRevision::FIRST,
                actor: Actor::Seat(requester),
                owner: Some(requester),
                user_override_reason: None,
            },
        )))
        .expect("decision is routed to the user");
    decision
}

fn create_inbox_count_fixture_owner(
    executor: &tokio::runtime::Runtime,
    runtime: &Runtime,
    project: ProjectId,
) -> SeatId {
    let requester = SeatId::new();
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat: requester,
            name: "Inbox count requester".to_owned(),
            role: "worker".to_owned(),
        }))
        .expect("inbox count requester is created");

    requester
}

fn create_inbox_count_fixture_decision(
    executor: &tokio::runtime::Runtime,
    runtime: &Runtime,
    project: ProjectId,
    requester: SeatId,
    name: &str,
) {
    let mut request = match inbox_decision_event(project).event {
        DomainEvent::DecisionCreated { snapshot } => snapshot.request,
        _ => unreachable!("decision fixture has a create event"),
    };
    let now = Timestamp::now();
    request.created_at = now;
    request.question = name.to_owned();
    request.origin = DecisionOrigin {
        task: None,
        obligation: None,
        requester,
    };
    request.route = vec![
        DecisionRouteHop {
            holder: Actor::Seat(requester),
            entered_at: now,
            state: hull_core::DecisionHopState::Current,
        },
        DecisionRouteHop {
            holder: Actor::User,
            entered_at: now,
            state: hull_core::DecisionHopState::Waiting,
        },
    ];
    request.current_hop = Some(0);
    let decision = request.id;
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateDecision(
            hull_runtime::CreateDecisionInput {
                command_id: CommandId::new(),
                actor: Actor::Seat(requester),
                owner: requester,
                request,
            },
        )))
        .expect("inbox count fixture decision is created");
    executor
        .block_on(runtime.submit(RuntimeCommand::AdvanceDecisionRoute(
            hull_runtime::AdvanceDecisionRouteInput {
                command_id: CommandId::new(),
                decision,
                expected_revision: DecisionRevision::FIRST,
                actor: Actor::Seat(requester),
                owner: Some(requester),
                user_override_reason: None,
            },
        )))
        .expect("inbox count fixture decision is routed to the user");
}

fn shell_harness_view(
    window: &mut gpui::Window,
    cx: &mut gpui::Context<EventConsumerHarness>,
) -> EventConsumerHarness {
    EventConsumerHarness {
        shell: cx.new(|cx| {
            super::super::AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(crate::fixtures::fixture_snapshot(
                        crate::fixtures::AppScreen::NoSeats,
                    )),
                },
            )
        }),
    }
}

fn pump_runtime_window(executor: &tokio::runtime::Runtime, window: &mut gpui::VisualTestContext) {
    executor.block_on(async {
        for _ in 0..16 {
            tokio::task::yield_now().await;
        }
    });
    window.run_until_parked();
}

fn wait_for_inbox_count(
    executor: &tokio::runtime::Runtime,
    window: &mut gpui::VisualTestContext,
    harness: &gpui::Entity<EventConsumerHarness>,
    expected: crate::decisions::InboxCountState,
    failure: &str,
) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        pump_runtime_window(executor, window);
        let count_state = window.update(|_, cx| harness.read(cx).shell.read(cx).inbox_count);
        if count_state == expected {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{failure}, last state after 5 seconds: {count_state:?}"
        );
        executor.block_on(async {
            tokio::time::sleep(Duration::from_millis(10)).await;
        });
    }
}

fn wait_for_mounted_inbox_decision(
    executor: &tokio::runtime::Runtime,
    window: &mut gpui::VisualTestContext,
    harness: &gpui::Entity<EventConsumerHarness>,
    decision: DecisionId,
) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        pump_runtime_window(executor, window);
        let contains_decision = window.update(|_, cx| {
            let shell = harness.read(cx).shell.read(cx);
            shell.inbox.as_ref().is_some_and(|inbox| {
                crate::decisions_view::tests::contains_visible_decision(inbox.read(cx), decision)
            })
        });
        if contains_decision {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "second decision did not appear in the mounted Inbox"
        );
        executor.block_on(async {
            tokio::time::sleep(Duration::from_millis(10)).await;
        });
    }
}

fn runtime_and_executor(root: &std::path::Path) -> (tokio::runtime::Runtime, Runtime) {
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("Runtime executor starts");
    let runtime = Runtime::new(
        Store::open(root.join("hull.sqlite")).expect("test Store opens"),
        root.join("artifacts"),
        vec![],
        vec![],
    )
    .expect("Runtime starts");
    (executor, runtime)
}

fn runtime_data(
    runtime: Runtime,
    executor: &tokio::runtime::Runtime,
    project: ProjectId,
    name: &str,
) -> crate::runtime_data::RuntimeProjectData {
    crate::runtime_data::test_support::runtime_project_data(
        runtime,
        executor.handle().clone(),
        project,
        name,
    )
}

fn inbox_decision_event(project: ProjectId) -> EventEnvelope {
    let scope = Scope::new(project, None, None).expect("project scope is valid");
    let now = Timestamp::now();
    EventEnvelope {
        id: EventId::new(),
        cursor: EventCursor::new(1),
        schema_version: 1,
        scope: JournalScope::Project(scope),
        aggregate: AggregateId::Project(project),
        aggregate_version: 1,
        correlation: CommandId::new(),
        causation: None,
        actor: Actor::User,
        occurred_at: now,
        event: DomainEvent::DecisionCreated {
            snapshot: DecisionSnapshot {
                request: DecisionRequest {
                    id: DecisionId::new(),
                    revision: DecisionRevision::FIRST,
                    scope,
                    created_at: now,
                    origin: DecisionOrigin {
                        task: None,
                        obligation: None,
                        requester: SeatId::new(),
                    },
                    route: vec![DecisionRouteHop {
                        holder: Actor::User,
                        entered_at: now,
                        state: hull_core::DecisionHopState::Current,
                    }],
                    current_hop: Some(0),
                    state: DecisionState::Open,
                    urgency: DecisionUrgency::Normal,
                    blocked: BlockedWorkContext {
                        items: Vec::new(),
                        summary: String::new(),
                    },
                    question_kind: DecisionQuestionKind::Choose,
                    question: "Choose a route".into(),
                    response_options: vec![DecisionOption {
                        id: DecisionOptionId::new(),
                        response: DecisionResponseKind::Choose,
                        label: "Continue".into(),
                        constraints: Vec::new(),
                    }],
                    evidence: Vec::new(),
                    proposal: None,
                    review_links: Vec::new(),
                },
                blocker_pin: None,
                source_run: None,
            },
        },
    }
}

#[test]
fn decision_event_resolves_only_its_project_and_decision_ids() {
    let project = ProjectId::new();
    let foreign_project = ProjectId::new();
    let event = inbox_decision_event(project);

    let expected = match &event.event {
        DomainEvent::DecisionCreated { snapshot } => snapshot.request.id,
        _ => unreachable!("fixture is a decision-created event"),
    };
    let changed = super::project_event_decision_changes(project, std::slice::from_ref(&event));
    assert_eq!(changed, vec![expected]);
    assert_eq!(
        super::project_event_decision_changes(foreign_project, &[event]),
        Vec::<DecisionId>::new()
    );
}

#[gpui::test]
fn app_shell_decision_event_refreshes_mounted_inbox(test_cx: &mut gpui::TestAppContext) {
    let root = tempfile::tempdir().expect("test data directory");
    let (executor, runtime) = runtime_and_executor(root.path());
    let (project, _) = open_test_project(&executor, &runtime, root.path(), "Inbox events");
    create_routed_decision(&executor, &runtime, project, "First question");
    let last_ack = executor
        .block_on(runtime.events_after(project, EventCursor::ZERO))
        .expect("initial Inbox event cursor loads")
        .next_cursor;
    let data = runtime_data(runtime.clone(), &executor, project, "Inbox events");
    test_cx.update(crate::theme::init_test_app);
    let (harness, window) = test_cx.add_window_view(shell_harness_view);

    window.update(|window, cx| {
        let shell_entity = harness.read(cx).shell.clone();
        shell_entity.update(cx, |shell, cx| {
            shell.runtime_data = Some(data.clone());
            shell.project_event_generation = 9;
            shell.destination = super::super::AppDestination::Inbox;
            shell.project_home = Some(crate::project_home::ProjectHomeModel::new(
                ProjectSelection::new(project, CommandId::new()),
                "Inbox events",
            ));
            shell.initialize_inbox(window, cx);
            shell.project_event_progress.seed(last_ack);
            shell.start_project_event_consumer(data.clone(), last_ack, 9, cx);
        });
    });

    wait_for_inbox_count(
        &executor,
        window,
        &harness,
        crate::decisions::InboxCountState::Ready(1),
        "initial decision event did not refresh the Inbox count",
    );

    let second_decision = create_routed_decision(&executor, &runtime, project, "Second question");
    let expected_cursor = executor
        .block_on(runtime.events_after(project, last_ack))
        .expect("new decision event page loads")
        .next_cursor;
    wait_for_inbox_count(
        &executor,
        window,
        &harness,
        crate::decisions::InboxCountState::Ready(2),
        "second decision event did not refresh the Inbox count",
    );
    wait_for_mounted_inbox_decision(&executor, window, &harness, second_decision);

    window.update(|_, cx| {
        let shell_entity = harness.read(cx).shell.clone();
        let shell = shell_entity.read(cx);
        assert_eq!(
            shell
                .runtime_data
                .as_ref()
                .map(crate::runtime_data::RuntimeProjectData::project),
            Some(project)
        );
        assert_eq!(
            shell
                .project_event_progress
                .resume_cursor(EventCursor::ZERO),
            expected_cursor
        );
        assert!(
            shell.inbox.is_some(),
            "Inbox remains mounted after the event"
        );
    });
    window.update(|_, cx| {
        let shell_entity = harness.read(cx).shell.clone();
        shell_entity.update(cx, |shell, _| shell.reset_project_event_consumer());
    });
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .expect("Runtime drains after Inbox event refresh");
}

struct FailedEventPageLog(std::sync::Arc<tokio::sync::Notify>);

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for FailedEventPageLog {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        if event.metadata().target() == "hull_app::shell::project_events"
            && *event.metadata().level() == tracing::Level::WARN
        {
            self.0.notify_one();
        }
    }
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Keeps the failed-page retry proof deterministic across consumer restart and repair."
)]
fn app_shell_retries_failed_event_page_from_last_acknowledged_cursor(
    test_cx: &mut gpui::TestAppContext,
) {
    let root = tempfile::tempdir().expect("test data directory");
    let (executor, runtime) = runtime_and_executor(root.path());
    let (project, _) = open_test_project(&executor, &runtime, root.path(), "Retry event page");
    create_routed_decision(&executor, &runtime, project, "First question");
    let last_ack = executor
        .block_on(runtime.events_after(project, EventCursor::ZERO))
        .expect("initial event cursor loads")
        .next_cursor;
    let data = runtime_data(runtime.clone(), &executor, project, "Retry event page");
    test_cx.update(crate::theme::init_test_app);
    let (harness, window) = test_cx.add_window_view(shell_harness_view);

    window.update(|window, cx| {
        let shell_entity = harness.read(cx).shell.clone();
        shell_entity.update(cx, |shell, cx| {
            shell.runtime_data = Some(data.clone());
            shell.project_event_generation = 11;
            shell.destination = super::super::AppDestination::Inbox;
            shell.project_home = Some(crate::project_home::ProjectHomeModel::new(
                ProjectSelection::new(project, CommandId::new()),
                "Retry event page",
            ));
            shell.initialize_inbox(window, cx);
            shell.project_event_progress.seed(last_ack);
            shell.start_project_event_consumer(data.clone(), last_ack, 11, cx);
        });
    });
    wait_for_inbox_count(
        &executor,
        window,
        &harness,
        crate::decisions::InboxCountState::Ready(1),
        "initial decision did not load into the Inbox",
    );

    window.update(|_, cx| {
        let shell_entity = harness.read(cx).shell.clone();
        shell_entity.update(cx, |shell, _| shell.reset_project_event_consumer());
    });
    pump_runtime_window(&executor, window);
    let second_decision = create_routed_decision(&executor, &runtime, project, "Second question");
    let expected_cursor = executor
        .block_on(runtime.events_after(project, last_ack))
        .expect("second decision event is persisted")
        .next_cursor;
    let database = rusqlite::Connection::open(root.path().join("hull.sqlite"))
        .expect("test database can inject a transient decode failure");
    let (event_row, original_payload): (i64, String) = database
        .query_row(
            "SELECT cursor, payload FROM events WHERE project_id=?1 AND cursor>?2 ORDER BY cursor LIMIT 1",
            rusqlite::params![project.to_string(), i64::try_from(last_ack.get()).unwrap_or(i64::MAX)],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("second event payload is available for the transient failure");
    let invalid_payload =
        format!("{{\"scope\":{{\"kind\":\"project\",\"id\":{{\"project\":\"{project}\"}}}}}}");
    database
        .execute(
            "UPDATE events SET payload=?1 WHERE cursor=?2",
            rusqlite::params![invalid_payload, event_row],
        )
        .expect("event payload becomes valid JSON with an invalid envelope");

    use tracing_subscriber::prelude::*;
    let failed_read = std::sync::Arc::new(tokio::sync::Notify::new());
    let subscriber = tracing_subscriber::registry().with(FailedEventPageLog(failed_read.clone()));
    let _subscriber = tracing::subscriber::set_default(subscriber);
    window.update(|_, cx| {
        let shell_entity = harness.read(cx).shell.clone();
        shell_entity.update(cx, |shell, cx| {
            let generation = shell.project_event_generation;
            shell.start_project_event_consumer(data.clone(), last_ack, generation, cx);
        });
    });
    let failure_observed = failed_read.notified();
    tokio::pin!(failure_observed);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        pump_runtime_window(&executor, window);
        if futures_util::FutureExt::now_or_never(failure_observed.as_mut()).is_some() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "consumer never reported the failed page read"
        );
        std::thread::yield_now();
    }
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert_eq!(
            shell
                .project_event_progress
                .resume_cursor(EventCursor::ZERO),
            last_ack,
            "failed page reads must not acknowledge or skip the event"
        );
    });

    database
        .execute(
            "UPDATE events SET payload=?1 WHERE cursor=?2",
            rusqlite::params![original_payload, event_row],
        )
        .expect("the persisted event is repaired for the consumer retry");
    wait_for_inbox_count(
        &executor,
        window,
        &harness,
        crate::decisions::InboxCountState::Ready(2),
        "consumer did not resubscribe and apply the repaired event page",
    );
    wait_for_mounted_inbox_decision(&executor, window, &harness, second_decision);
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert_eq!(
            shell
                .project_event_progress
                .resume_cursor(EventCursor::ZERO),
            expected_cursor,
            "successful replay advances from the last acknowledged cursor"
        );
    });
    window.update(|_, cx| {
        let shell_entity = harness.read(cx).shell.clone();
        shell_entity.update(cx, |shell, _| shell.reset_project_event_consumer());
    });
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .expect("Runtime drains after event page recovery");
}

#[gpui::test]
fn global_inbox_count_refreshes_full_membership_on_startup_and_navigation(
    test_cx: &mut gpui::TestAppContext,
) {
    let root = tempfile::tempdir().expect("test data directory");
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("Runtime executor starts");
    let store = Store::open(root.path().join("hull.sqlite")).expect("test Store opens");
    for index in 0..PROJECT_PAGE_SIZE {
        store
            .create_project(
                CommandId::new(),
                ProjectId::new(),
                &format!("Filler {index:03}"),
                std::path::Path::new("/project"),
            )
            .expect("filler project is persisted");
    }
    let runtime =
        Runtime::new(store, root.path().join("artifacts"), vec![], vec![]).expect("Runtime starts");
    let (project, _) = open_test_project(&executor, &runtime, root.path(), "Global Inbox");
    let requester = create_inbox_count_fixture_owner(&executor, &runtime, project);
    create_inbox_count_fixture_decision(&executor, &runtime, project, requester, "First question");
    let data = runtime_data(runtime.clone(), &executor, project, "Global Inbox");
    test_cx.update(crate::theme::init_test_app);
    let (harness, window) = test_cx.add_window_view(shell_harness_view);

    window.update(|_, cx| {
        let shell_entity = harness.read(cx).shell.clone();
        shell_entity.update(cx, |shell, cx| {
            shell.runtime_data = Some(data.clone());
            shell.destination = super::super::AppDestination::ProjectHome;
            shell.request_project_list(cx);
        });
    });

    wait_for_inbox_count(
        &executor,
        window,
        &harness,
        crate::decisions::InboxCountState::Ready(1),
        "initial full-membership count did not load",
    );

    window.update(|_, cx| {
        let shell_entity = harness.read(cx).shell.clone();
        let shell = shell_entity.read(cx);
        assert!(shell.destination == super::super::AppDestination::ProjectHome);
        assert!(shell.sidebar.read(cx).next_offset.is_some());
        assert!(
            shell.inbox.is_none(),
            "startup must not initialize the Inbox view"
        );
        let listed = shell.sidebar.read(cx).projects();
        assert!(listed.iter().all(|item| item.id != project));
    });

    for index in 1..105 {
        create_inbox_count_fixture_decision(
            &executor,
            &runtime,
            project,
            requester,
            &format!("Question {index}"),
        );
    }

    wait_for_inbox_count(
        &executor,
        window,
        &harness,
        crate::decisions::InboxCountState::Ready(105),
        "event refresh did not load all projects",
    );

    window.update(|window, cx| {
        let shell_entity = harness.read(cx).shell.clone();
        shell_entity.update(cx, |shell, cx| shell.enter_inbox(window, cx));
    });
    assert_eq!(
        window.update(|_, cx| harness.read(cx).shell.read(cx).inbox_count),
        crate::decisions::InboxCountState::Loading,
        "re-entering Inbox starts a fresh full-membership count"
    );
    wait_for_inbox_count(
        &executor,
        window,
        &harness,
        crate::decisions::InboxCountState::Ready(105),
        "navigation refresh did not restore the full count",
    );

    window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(shell.destination == super::super::AppDestination::Inbox);
        let listed = shell.sidebar.read(cx).projects();
        assert!(listed.iter().all(|item| item.id != project));
    });
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .expect("Runtime drains after global Inbox refresh");
}

#[test]
fn stale_event_projection_is_skipped_without_blocking_page_ack() {
    let acknowledged = EventCursor::new(10);
    let page = EventCursor::new(11);
    let newer_projection = EventCursor::new(12);
    let mut progress = ProjectEventProgress::default();
    progress.seed(acknowledged);
    assert!(progress.try_apply_projection(newer_projection));

    assert!(!progress.try_apply_projection(page));
    progress.acknowledge(page);
    assert_eq!(progress.applied_cursor(), Some(newer_projection));
    assert_eq!(progress.resume_cursor(EventCursor::ZERO), page);
}
