use crate::shell::ProjectSelection;
use crate::sidebar::PROJECT_PAGE_SIZE;
use gpui::{AppContext as _, IntoElement, ParentElement, Render, Styled};
use hull_core::{
    Actor, BlockedWorkContext, CommandId, DecisionId, DecisionOption, DecisionOptionId,
    DecisionOrigin, DecisionQuestionKind, DecisionRequest, DecisionResponseKind, DecisionRevision,
    DecisionRouteHop, DecisionSnapshot, DecisionState, DecisionUrgency, DomainEvent, EventCursor,
    EventEnvelope, EventId, JournalScope, ProjectId, Scope, SeatId, Timestamp,
};
use hull_runtime::{Runtime, ShutdownMode, Store};
use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
    time::Duration,
};
use tokio::sync::mpsc;

mod run_change_race;

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub(crate) enum RequestKind {
    Home,
    Page,
}

type RequestGate = (
    mpsc::UnboundedSender<()>,
    tokio::sync::oneshot::Receiver<()>,
);
static REQUEST_GATES: OnceLock<Mutex<HashMap<(ProjectId, RequestKind), RequestGate>>> =
    OnceLock::new();
static PAGE_OBSERVERS: OnceLock<Mutex<HashMap<ProjectId, mpsc::UnboundedSender<()>>>> =
    OnceLock::new();

pub(crate) fn observe_page_request(project: ProjectId) {
    if let Some(observer) = PAGE_OBSERVERS
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .get(&project)
    {
        let _test_result = observer.send(());
    }
}

fn hold_request(
    project: ProjectId,
    kind: RequestKind,
) -> (
    mpsc::UnboundedReceiver<()>,
    tokio::sync::oneshot::Sender<()>,
) {
    let (started, observed) = mpsc::unbounded_channel();
    let (release, waiting) = tokio::sync::oneshot::channel();
    REQUEST_GATES
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .insert((project, kind), (started, waiting));
    (observed, release)
}

pub(crate) async fn wait_for_request(project: ProjectId, kind: RequestKind) {
    let gate = REQUEST_GATES
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .remove(&(project, kind));
    if let Some((started, waiting)) = gate {
        let _test_result = started.send(());
        let _test_result = waiting.await;
    }
}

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
    let project_root = root.join(project.as_uuid().to_string());
    std::fs::create_dir_all(&project_root).expect("project root exists");
    executor
        .block_on(runtime.create_project(CommandId::new(), project, name.to_owned(), project_root))
        .expect("project is created in the Runtime");
    (project, latest_event_cursor(executor, runtime, project))
}

fn latest_event_cursor(
    executor: &tokio::runtime::Runtime,
    runtime: &Runtime,
    project: ProjectId,
) -> EventCursor {
    executor
        .block_on(runtime.events_after(project, EventCursor::ZERO))
        .expect("journal cursor loads")
        .next_cursor
}

fn create_routed_decision(
    executor: &tokio::runtime::Runtime,
    runtime: &Runtime,
    store: &Store,
    project: ProjectId,
    name: &str,
) -> DecisionId {
    let requester = SeatId::new();
    executor
        .block_on(runtime.create_seat(
            CommandId::new(),
            project,
            requester,
            format!("{name} requester"),
            "worker".to_owned(),
        ))
        .expect("decision requester is created");

    let task = hull_core::TaskId::new();
    executor
        .block_on(runtime.create_work(hull_core::CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None).expect("project scope is valid"),
            title: name.to_owned(),
            outcome: "The question is answered".to_owned(),
            done_condition: "The selected option is recorded".to_owned(),
            owner: requester,
            source_revision: None,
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
    store
        .create_decision(hull_runtime::CreateDecisionInput {
            command_id: CommandId::new(),
            actor: Actor::Seat(requester),
            owner: requester,
            request,
        })
        .expect("decision is created in Runtime");
    store
        .advance_decision_route(hull_runtime::AdvanceDecisionRouteInput {
            command_id: CommandId::new(),
            decision,
            expected_revision: DecisionRevision::FIRST,
            actor: Actor::Seat(requester),
            owner: Some(requester),
            user_override_reason: None,
        })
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
        .block_on(runtime.create_seat(
            CommandId::new(),
            project,
            requester,
            "Inbox count requester".to_owned(),
            "worker".to_owned(),
        ))
        .expect("inbox count requester is created");

    requester
}

fn create_inbox_count_fixture_decision(
    store: &Store,
    project: ProjectId,
    requester: SeatId,
    name: &str,
) -> DecisionId {
    let mut request = match inbox_decision_event(project).event {
        DomainEvent::DecisionCreated { snapshot } => snapshot.request,
        _ => unreachable!("decision fixture has a create event"),
    };
    let now = Timestamp::now();
    request.created_at = now;
    request.question = name.to_owned();
    request.origin = DecisionOrigin {
        task: None,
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
    store
        .create_decision(hull_runtime::CreateDecisionInput {
            command_id: CommandId::new(),
            actor: Actor::Seat(requester),
            owner: requester,
            request,
        })
        .expect("inbox count fixture decision is created");
    store
        .advance_decision_route(hull_runtime::AdvanceDecisionRouteInput {
            command_id: CommandId::new(),
            decision,
            expected_revision: DecisionRevision::FIRST,
            actor: Actor::Seat(requester),
            owner: Some(requester),
            user_override_reason: None,
        })
        .expect("inbox count fixture decision is routed to the user");
    decision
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
                    shell_path: None,
                    inherited_shell_environment: Vec::new(),
                    fixture: Some(crate::view_model::fixture_snapshot(
                        crate::view_model::CaptureState::NoSeats,
                    )),
                },
            )
        }),
    }
}

async fn receive_with_window<T>(
    receiver: &mut mpsc::UnboundedReceiver<T>,
    window: &gpui::VisualTestContext,
) -> T {
    let timeout = window.executor().timer(Duration::from_secs(5));
    match futures_util::future::select(Box::pin(receiver.recv()), Box::pin(timeout)).await {
        futures_util::future::Either::Left((Some(value), _)) => value,
        futures_util::future::Either::Left((None, _)) => {
            panic!("AppShell event consumer channel closed before reporting")
        }
        futures_util::future::Either::Right(_) => {
            panic!("AppShell event consumer did not report in time")
        }
    }
}

async fn wait_for_inbox_decision(
    window: &mut gpui::VisualTestContext,
    harness: &gpui::Entity<EventConsumerHarness>,
    decision: DecisionId,
) {
    let inbox = window.update(|_, cx| {
        harness
            .read(cx)
            .shell
            .read(cx)
            .inbox
            .clone()
            .expect("Inbox is mounted")
    });
    crate::notification_test_support::wait_for_view(
        window,
        &inbox,
        Duration::from_secs(5),
        |inbox, _| inbox.contains_decision_for_test(decision),
    )
    .await;
}

async fn wait_for_inbox_count(
    window: &mut gpui::VisualTestContext,
    harness: &gpui::Entity<EventConsumerHarness>,
    expected: crate::decisions::InboxCountState,
) {
    let shell = window.update(|_, cx| harness.read(cx).shell.clone());
    crate::notification_test_support::wait_for_view(
        window,
        &shell,
        Duration::from_secs(5),
        |shell, _| shell.inbox_count == expected,
    )
    .await;
}

fn runtime_and_executor(root: &std::path::Path) -> (tokio::runtime::Runtime, Runtime, Store) {
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("Runtime executor starts");
    let store = Store::open(root.join("hull.sqlite")).expect("test Store opens");
    let runtime = Runtime::new(store.clone(), root.join("artifacts"), vec![], vec![])
        .expect("Runtime starts");
    (executor, runtime, store)
}

fn runtime_data(
    runtime: Runtime,
    executor: &tokio::runtime::Runtime,
    project: ProjectId,
    name: &str,
) -> crate::runtime_data::RuntimeProjectData {
    crate::runtime_data::RuntimeProjectData::for_test(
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
        scope: JournalScope::Project(scope),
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

#[gpui::test]
async fn app_shell_decision_event_refreshes_mounted_inbox_and_preserves_unrelated_confirmation(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().expect("test data directory");
    let (executor, runtime, store) = runtime_and_executor(root.path());
    let (project, _) = open_test_project(&executor, &runtime, root.path(), "Inbox events");
    let first_decision =
        create_routed_decision(&executor, &runtime, &store, project, "First question");
    let data = runtime_data(runtime.clone(), &executor, project, "Inbox events");
    test_cx.update(crate::theme::init_test_app);
    let (harness, window) = test_cx.add_window_view(shell_harness_view);

    window.update(|window, cx| {
        let shell_entity = harness.read(cx).shell.clone();
        shell_entity.update(cx, |shell, cx| {
            shell.runtime_data = Some(data.clone());
            shell.destination = super::super::AppDestination::Inbox;
            shell.project_home = Some(crate::project_home::ProjectHomeModel::new(
                ProjectSelection::new(project, CommandId::new()),
                "Inbox events",
            ));
            shell.initialize_inbox(window, cx);
        });
    });

    wait_for_inbox_decision(window, &harness, first_decision).await;
    window.update(|window, cx| {
        let shell_entity = harness.read(cx).shell.clone();
        shell_entity.update(cx, |shell, cx| {
            let inbox = shell.inbox.as_ref().expect("Inbox is mounted");
            inbox.update(cx, |inbox, cx| {
                assert!(inbox.prepare_confirmation_for_test(first_decision, window, cx));
            });
        });
    });

    let second_decision =
        create_routed_decision(&executor, &runtime, &store, project, "Second question");
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            drop(shell.refresh_data_change(
                (Some(project), Some(second_decision)),
                false,
                window,
                cx,
            ));
        });
    });
    wait_for_inbox_decision(window, &harness, second_decision).await;
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            drop(shell.refresh_data_change((Some(project), None), false, window, cx));
        });
    });
    wait_for_inbox_decision(window, &harness, second_decision).await;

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
        let inbox = shell
            .inbox
            .as_ref()
            .expect("Inbox remains mounted")
            .read(cx);
        assert!(inbox.contains_decision_for_test(first_decision));
        assert!(inbox.contains_decision_for_test(second_decision));
        assert_eq!(inbox.confirmation_decision_for_test(), Some(first_decision));
    });
    window.update(|_, cx| {
        let shell_entity = harness.read(cx).shell.clone();
        shell_entity.update(cx, |shell, _| shell.reset_project_event_consumer());
    });
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .expect("Runtime drains after Inbox event refresh");
}

#[gpui::test]
async fn opening_inbox_waits_for_busy_reads_instead_of_showing_an_error(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let (executor, runtime, store) = runtime_and_executor(root.path());
    let (project, _) = open_test_project(&executor, &runtime, root.path(), "Inbox contention");
    let owner = create_inbox_count_fixture_owner(&executor, &runtime, project);
    let first = create_inbox_count_fixture_decision(&store, project, owner, "Question 0");
    for index in 1..11 {
        create_inbox_count_fixture_decision(&store, project, owner, &format!("Question {index}"));
    }
    let data = runtime_data(runtime.clone(), &executor, project, "Inbox contention");
    test_cx.update(crate::theme::init_test_app);
    let (harness, window) = test_cx.add_window_view(shell_harness_view);
    let shell = window.update(|_, cx| harness.read(cx).shell.clone());
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.runtime_data = Some(data.clone());
            shell.request_project_list(cx);
        })
    });
    wait_for_inbox_count(
        window,
        &harness,
        crate::decisions::InboxCountState::Ready(11),
    )
    .await;
    let held = crate::runtime_data::test_support::occupy_read_slots(&data);
    window.update(|window, cx| shell.update(cx, |shell, cx| shell.enter_inbox(window, cx)));
    let host = data.host_data();
    let read = host.load_inbox(
        CommandId::new(),
        vec![project],
        hull_runtime::DecisionInboxFilter::WaitingOnYou,
        None,
    );
    futures_util::pin_mut!(read);
    assert!(
        futures_util::poll!(read.as_mut()).is_pending(),
        "contention must wait rather than return Busy"
    );
    drop(held);
    assert_eq!(read.await.result.unwrap().decisions.len(), 11);
    let inbox = window.update(|_, cx| shell.read(cx).inbox.clone().unwrap());
    crate::notification_test_support::wait_for_view(
        window,
        &inbox,
        Duration::from_secs(5),
        |inbox, _| inbox.contains_decision_for_test(first),
    )
    .await;
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn decision_notifications_baseline_deduplicate_and_rebaseline(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let (executor, runtime, store) = runtime_and_executor(root.path());
    let (project, _) = open_test_project(&executor, &runtime, root.path(), "Notifications");
    let owner = create_inbox_count_fixture_owner(&executor, &runtime, project);
    create_inbox_count_fixture_decision(&store, project, owner, "Already waiting");
    let data = runtime_data(runtime.clone(), &executor, project, "Notifications").host_data();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_app_identity("com.example.hull-test", "Hull test");
    });
    let (harness, window) = test_cx.add_window_view(shell_harness_view);
    let shell = window.update(|_, cx| harness.read(cx).shell.clone());
    window.deactivate_window();
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.refresh_decision_notifications(data.clone(), true, cx)
        })
    });
    window
        .condition(&shell, |shell, _| {
            shell
                .actionable_decisions
                .as_ref()
                .is_some_and(|ids| ids.len() == 1)
        })
        .await;
    create_inbox_count_fixture_decision(&store, project, owner, "New question");
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.refresh_decision_notifications(data.clone(), false, cx)
        })
    });
    window
        .condition(&shell, |shell, _| {
            shell
                .actionable_decisions
                .as_ref()
                .is_some_and(|ids| ids.len() == 2)
        })
        .await;
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.refresh_decision_notifications(data.clone(), false, cx)
        })
    });
    window
        .condition(&shell, |shell, _| {
            shell.decision_notification_task.is_none()
        })
        .await;
    create_inbox_count_fixture_decision(&store, project, owner, "While disconnected");
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.refresh_decision_notifications(data.clone(), true, cx)
        })
    });
    window
        .condition(&shell, |shell, _| {
            shell
                .actionable_decisions
                .as_ref()
                .is_some_and(|ids| ids.len() == 3)
        })
        .await;
    assert_eq!(
        test_cx.shown_system_notifications().len(),
        1,
        "one newly actionable question, no duplicate or rebaseline replay"
    );
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn global_inbox_count_refreshes_full_membership_on_startup_and_navigation(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().expect("test data directory");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("Runtime executor starts");
    let store = Store::open(root.path().join("hull.sqlite")).expect("test Store opens");
    for index in 0..PROJECT_PAGE_SIZE {
        let project_root = root.path().join(format!("filler-{index:03}"));
        std::fs::create_dir_all(&project_root).expect("filler root exists");
        store
            .create_project(
                CommandId::new(),
                ProjectId::new(),
                &format!("Filler {index:03}"),
                &project_root,
            )
            .expect("filler project is persisted");
    }
    let runtime = Runtime::new(store.clone(), root.path().join("artifacts"), vec![], vec![])
        .expect("Runtime starts");
    let (project, _) = open_test_project(&executor, &runtime, root.path(), "Global Inbox");
    let requester = create_inbox_count_fixture_owner(&executor, &runtime, project);
    create_inbox_count_fixture_decision(&store, project, requester, "First question");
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
        window,
        &harness,
        crate::decisions::InboxCountState::Ready(1),
    )
    .await;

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
            &store,
            project,
            requester,
            &format!("Question {index}"),
        );
    }
    // Direct fixture writes bypass Runtime invalidation; exercise the same refresh it triggers.
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| shell.refresh_inbox_count(cx));
    });

    wait_for_inbox_count(
        window,
        &harness,
        crate::decisions::InboxCountState::Ready(105),
    )
    .await;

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
        window,
        &harness,
        crate::decisions::InboxCountState::Ready(105),
    )
    .await;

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

async fn retry_failed_completed_page(
    window: &mut gpui::VisualTestContext,
    shell: &gpui::Entity<super::super::AppShell>,
    offset: usize,
) {
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            let home = shell.project_home.as_mut().unwrap();
            home.completed_work_offset = offset;
            home.completed_work = crate::project_home::ProjectHomeSection::Failed(
                crate::runtime_data::ProjectLoadError::Busy,
            );
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    let project = window.update(|_, cx| shell.read(cx).project_home.as_ref().unwrap().project);
    let (mut started, release) = hold_request(project, RequestKind::Page);
    let retry = window.debug_bounds("retry-completed-results").unwrap();
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    receive_with_window(&mut started, window).await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| {
                    snapshot.role() == Some(gpui::Role::Status)
                        && snapshot.label() == Some("Loading results…")
                        && snapshot.focused() == Some(true)
                })
        );
    });
    release.send(()).unwrap();
    window.condition(shell, |shell, _| {
        shell.project_home.as_ref().is_some_and(|home| {
            home.completed_work_offset == offset
                && matches!(&home.completed_work, crate::project_home::ProjectHomeSection::Ready(items) if items.is_empty())
                && matches!(home.pods, crate::project_home::ProjectHomeSection::Ready(_))
        })
    }).await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            shell
                .read(cx)
                .project_completed_work_focus
                .is_focused(window)
        );
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| {
                    snapshot.role() == Some(gpui::Role::Status)
                        && snapshot.label() == Some("No more results")
                        && snapshot.focused() == Some(true)
                })
        );
    });
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises mounted tab order and Inbox navigation together."
)]
async fn project_home_waiting_link_opens_project_inbox(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let runtime = Runtime::new(store, root.path().join("artifacts"), vec![], vec![]).unwrap();
    let (project, _) = open_test_project(&executor, &runtime, root.path(), "Inbox link");
    let data = runtime_data(runtime.clone(), &executor, project, "Inbox link");
    test_cx.update(crate::theme::init_test_app);
    let (harness, window) = test_cx.add_window_view(shell_harness_view);
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell.runtime_data = Some(data);
            shell.destination = super::super::AppDestination::ProjectHome;
            let mut home = crate::project_home::ProjectHomeModel::new(
                ProjectSelection::new(project, CommandId::new()),
                "Inbox link",
            );
            home.needs_you = crate::project_home::ProjectHomeSection::Ready(3);
            shell.project_home = Some(home);
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    window.update(|window, cx| {
        window.blur(cx);
        window.focus_next(cx);
    });
    let mut focus_order = Vec::new();
    for _ in 0..30 {
        let focused = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .find(|snapshot| snapshot.focused() == Some(true))
                .and_then(|snapshot| snapshot.label().map(str::to_owned))
        });
        if let Some(label) = focused
            && (label == "Message lead" || label == "3 waiting in Inbox")
        {
            if !focus_order.contains(&label) {
                focus_order.push(label);
            }
            if focus_order.len() == 2 {
                break;
            }
        }
        window.simulate_keystrokes("tab");
    }
    assert_eq!(focus_order, ["Message lead", "3 waiting in Inbox"]);
    let button = window
        .debug_bounds("project-home-inbox")
        .expect("Inbox link");
    window.simulate_click(button.center(), gpui::Modifiers::default());
    window.update(|_, cx| {
        assert_eq!(
            harness.read(cx).shell.read(cx).destination,
            super::super::AppDestination::ProjectInbox(project)
        );
    });
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn completed_results_failure_names_only_that_section_and_retry_reloads_it(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let runtime = Runtime::new(store, root.path().join("artifacts"), vec![], vec![]).unwrap();
    let (project, _) = open_test_project(&executor, &runtime, root.path(), "Results retry");
    let data = runtime_data(runtime.clone(), &executor, project, "Results retry");
    test_cx.update(crate::theme::init_test_app);
    let (harness, window) = test_cx.add_window_view(shell_harness_view);
    window.update(|window, cx| {
        let shell_entity = harness.read(cx).shell.clone();
        shell_entity.update(cx, |shell, cx| {
            shell.runtime_data = Some(data);
            shell.destination = super::super::AppDestination::ProjectHome;
            let mut home = crate::project_home::ProjectHomeModel::new(
                ProjectSelection::new(project, CommandId::new()),
                "Results retry",
            );
            home.completed_work = crate::project_home::ProjectHomeSection::Failed(
                crate::runtime_data::ProjectLoadError::Busy,
            );
            home.completed_work_offset = 5;
            home.pods = crate::project_home::ProjectHomeSection::Ready(Vec::new());
            shell.project_home = Some(home);
            cx.notify();
        });
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert_eq!(
            snapshots
                .iter()
                .filter(|snapshot| snapshot.label() == Some("Couldn't load completed results"))
                .count(),
            1
        );
        assert!(!snapshots.iter().any(|snapshot| snapshot.label()
            == Some("Couldn't load this project")
            || snapshot.label() == Some("Results could not be loaded")));
        assert!(
            snapshots
                .iter()
                .any(|snapshot| snapshot.role() == Some(gpui::Role::Button)
                    && snapshot.label() == Some("Retry"))
        );
    });
    let shell = window.update(|_, cx| harness.read(cx).shell.clone());
    retry_failed_completed_page(window, &shell, 5).await;
    retry_failed_completed_page(window, &shell, 0).await;
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn project_home_accept_button_persists_result_and_retries_runtime_failure(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().expect("test data directory");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let runtime =
        Runtime::new(store.clone(), root.path().join("artifacts"), vec![], vec![]).unwrap();
    let (project, _) = open_test_project(&executor, &runtime, root.path(), "Completed result");
    let owner = SeatId::new();
    executor
        .block_on(runtime.create_seat(
            CommandId::new(),
            project,
            owner,
            "Result owner".to_owned(),
            "worker".to_owned(),
        ))
        .expect("work owner is created");
    let task = hull_core::TaskId::new();
    executor
        .block_on(runtime.create_work(hull_core::CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None).expect("project scope is valid"),
            title: "Ship the result".to_owned(),
            outcome: "A durable result".to_owned(),
            done_condition: "The result is accepted".to_owned(),
            owner,
            source_revision: None,
        }))
        .expect("work is created");
    let run = hull_core::RunId::new();
    store
        .begin_run(&hull_runtime::NewRun {
            id: run,
            target: hull_core::RunTarget::Project { project, task },
            seat: owner,
            route_id: "test-route".to_owned(),
            model: "test-model".to_owned(),
        })
        .expect("running attempt is created");
    store
        .declare_work_completed(
            CommandId::new(),
            task,
            run,
            hull_core::AttemptId::FIRST,
            owner,
            "The feature is complete".to_owned(),
            Vec::new(),
        )
        .expect("task completion and result are persisted");

    let data = runtime_data(runtime.clone(), &executor, project, "Completed result");
    let result = executor
        .block_on(runtime.project_completed_work(
            project,
            hull_runtime::PROJECT_COMPLETED_WORK_PAGE_SIZE,
            0,
        ))
        .expect("completed result loads");
    test_cx.update(crate::theme::init_test_app);
    let (harness, window) = test_cx.add_window_view(shell_harness_view);
    window.update(|window, cx| {
        let shell_entity = harness.read(cx).shell.clone();
        shell_entity.update(cx, |shell, cx| {
            shell.runtime_data = Some(data.clone());
            shell.destination = super::super::AppDestination::ProjectHome;
            shell.project_home = Some(crate::project_home::ProjectHomeModel::new(
                ProjectSelection::new(project, CommandId::new()),
                "Completed result",
            ));
            let home = shell
                .project_home
                .as_mut()
                .expect("Project Home is mounted");
            home.completed_work = crate::project_home::ProjectHomeSection::Ready(result.clone());
            cx.notify();
        });
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        for (role, label) in [
            (gpui::Role::Label, "Ship the result"),
            (gpui::Role::Label, "The feature is complete"),
            (
                gpui::Role::Button,
                "Accept completed result: Ship the result",
            ),
        ] {
            assert!(
                snapshots.iter().any(
                    |snapshot| snapshot.role() == Some(role) && snapshot.label() == Some(label)
                ),
                "missing accessible {label}"
            );
        }
    });

    let button = window
        .debug_bounds("project-home-accept")
        .expect("completed result renders its Accept button");
    window.simulate_click(button.center(), gpui::Modifiers::default());
    let shell = window.update(|_, cx| harness.read(cx).shell.clone());
    window
        .condition(&shell, |shell, _| {
            shell
                .project_home
                .as_ref()
                .is_some_and(|home| match &home.completed_work {
                    crate::project_home::ProjectHomeSection::Ready(items) => items
                        .iter()
                        .any(|item| item.task == task && item.accepted_at.is_some()),
                    _ => false,
                })
        })
        .await;
    assert_eq!(
        window.update(|window, cx| {
            let shell = harness.read(cx).shell.read(cx);
            (
                shell.project_completed_work_focus.is_focused(window),
                shell
                    .project_home
                    .as_ref()
                    .and_then(|home| home.acceptance_notice.clone()),
            )
        }),
        (true, Some("Accepted: Ship the result".to_owned()))
    );
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(snapshots.iter().any(|snapshot| {
            snapshot.role() == Some(gpui::Role::Status)
                && snapshot.label() == Some("Accepted: Ship the result")
                && snapshot.focused() == Some(true)
        }));
        assert!(snapshots.iter().any(|snapshot| {
            snapshot.role() == Some(gpui::Role::Label)
                && snapshot.label() == Some("Accepted: Ship the result")
        }));
        assert!(!snapshots.iter().any(|snapshot| {
            snapshot.role() == Some(gpui::Role::Button)
                && snapshot.label() == Some("Accepted: Ship the result")
        }));
    });
    assert!(
        executor
            .block_on(runtime.work_snapshot(project, task, 16))
            .unwrap()
            .accepted_at
            .is_some()
    );

    let mut rejected_result = result[0].clone();
    let retry_task = hull_core::TaskId::new();
    rejected_result.task = retry_task;
    rejected_result.accepted_at = None;
    window.update(|window, cx| {
        let shell_entity = harness.read(cx).shell.clone();
        shell_entity.update(cx, |shell, cx| {
            let home = shell
                .project_home
                .as_mut()
                .expect("Project Home is mounted");
            home.completed_work =
                crate::project_home::ProjectHomeSection::Ready(vec![rejected_result.clone()]);
            home.acceptance_error = None;
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    let rejected_button = window
        .debug_bounds("project-home-accept")
        .expect("unaccepted result remains actionable");
    window.simulate_click(rejected_button.center(), gpui::Modifiers::default());

    let error = "Couldn't accept this result. Try again.";
    window
        .condition(&shell, |shell, _| {
            shell
                .project_home
                .as_ref()
                .and_then(|home| home.acceptance_error.as_deref())
                == Some(error)
        })
        .await;
    store
        .finish_run(run, hull_core::RunState::Completed, owner, None)
        .unwrap();
    // Make the previously missing task valid before retrying, so completion is observed
    // through the durable result rather than racing an immediately restored error.
    executor
        .block_on(runtime.create_work(hull_core::CreateWorkInput {
            command_id: CommandId::new(),
            task: retry_task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Retry result".to_owned(),
            outcome: "A durable retry".to_owned(),
            done_condition: "The retry is accepted".to_owned(),
            owner,
            source_revision: None,
        }))
        .unwrap();
    let retry_run = hull_core::RunId::new();
    store
        .begin_run(&hull_runtime::NewRun {
            id: retry_run,
            target: hull_core::RunTarget::Project {
                project,
                task: retry_task,
            },
            seat: owner,
            route_id: "test-route".to_owned(),
            model: "test-model".to_owned(),
        })
        .unwrap();
    store
        .declare_work_completed(
            CommandId::new(),
            retry_task,
            retry_run,
            hull_core::AttemptId::FIRST,
            owner,
            "The retry is complete".to_owned(),
            Vec::new(),
        )
        .unwrap();
    window.update(|window, cx| window.draw(cx).clear(cx));
    let retry_button = window
        .debug_bounds("project-home-accept")
        .expect("failed result keeps its Accept button available");
    window.simulate_click(retry_button.center(), gpui::Modifiers::default());
    window
        .condition(&shell, |shell, _| {
            shell.project_home.as_ref().is_some_and(|home| {
                home.acceptance_error.is_none() && home.acceptance_notice.is_some()
            })
        })
        .await;
    assert!(
        executor
            .block_on(runtime.work_snapshot(project, retry_task, 16))
            .unwrap()
            .accepted_at
            .is_some()
    );
    store
        .finish_run(retry_run, hull_core::RunState::Completed, owner, None)
        .unwrap();
    for index in 0..6 {
        let task = hull_core::TaskId::new();
        executor
            .block_on(runtime.create_work(hull_core::CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                title: format!("Additional result {index}"),
                outcome: "Done".into(),
                done_condition: "Reviewed".into(),
                owner,
                source_revision: None,
            }))
            .unwrap();
        let run = hull_core::RunId::new();
        store
            .begin_run(&hull_runtime::NewRun {
                id: run,
                target: hull_core::RunTarget::Project { project, task },
                seat: owner,
                route_id: "test-route".into(),
                model: "test-model".into(),
            })
            .unwrap();
        store
            .declare_work_completed(
                CommandId::new(),
                task,
                run,
                hull_core::AttemptId::FIRST,
                owner,
                "Done".into(),
                Vec::new(),
            )
            .unwrap();
        store
            .finish_run(run, hull_core::RunState::Completed, owner, None)
            .unwrap();
        if index == 2 {
            assert_eq!(
                executor
                    .block_on(data.completed_work_page(0))
                    .unwrap()
                    .len(),
                5
            );
        }
    }
    let first_page = executor.block_on(data.completed_work_page(0)).unwrap();
    assert_eq!(first_page.len(), 6);
    let exactly_five = first_page[..5].to_vec();
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            let home = shell.project_home.as_mut().unwrap();
            home.completed_work = crate::project_home::ProjectHomeSection::Ready(exactly_five);
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    let next = window.debug_bounds("completed-results-next").unwrap();
    window.simulate_click(next.center(), gpui::Modifiers::default());
    assert_eq!(
        window.update(|_, cx| harness
            .read(cx)
            .shell
            .read(cx)
            .project_home
            .as_ref()
            .unwrap()
            .completed_work_offset),
        0
    );
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            let home = shell.project_home.as_mut().unwrap();
            home.accepting_work = None;
            home.completed_work = crate::project_home::ProjectHomeSection::Ready(first_page);
            cx.notify();
        });
        window.draw(cx).clear(cx);
        let labels: Vec<_> = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .filter(|snapshot| snapshot.role() == Some(gpui::Role::Button))
            .filter_map(|snapshot| snapshot.label().map(str::to_owned))
            .filter(|label| label.starts_with("Accept completed result: "))
            .collect();
        assert_eq!(labels.len(), 5);
        let mut unique = labels.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(
            unique.len(),
            5,
            "each result has a distinct acceptance name"
        );
    });
    window.update(|window, cx| {
        let focus = harness
            .read(cx)
            .shell
            .read(cx)
            .project_completed_work_focus
            .clone();
        focus.focus(window, cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("shift-tab");
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_keystrokes("enter");
    window.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    window.condition(&shell, |shell, _| shell.project_home.as_ref().is_some_and(|home| {
        home.completed_work_offset == 5 && matches!(&home.completed_work, crate::project_home::ProjectHomeSection::Ready(items) if items.len() == 3)
    })).await;
    assert!(window.update(|window, cx| {
        harness
            .read(cx)
            .shell
            .read(cx)
            .project_completed_work_focus
            .is_focused(window)
    }));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| snapshot.role() == Some(gpui::Role::Status)
                    && snapshot.label() == Some("Showing results 6–8")
                    && snapshot.focused() == Some(true))
        );
    });
    let later_page = executor.block_on(data.completed_work_page(5)).unwrap();
    let externally_accepted = later_page
        .iter()
        .find(|item| item.accepted_at.is_none())
        .cloned()
        .expect("an unaccepted result is displayed on the later page");
    executor
        .block_on(data.accept_completed_work(externally_accepted.task))
        .expect("another actor accepts a result");
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| shell.refresh_completed_work(cx));
    });
    window
        .condition(&shell, |shell, _| {
            shell.project_home.as_ref().is_some_and(|home| {
                home.completed_work_offset == 5
                    && matches!(&home.completed_work, crate::project_home::ProjectHomeSection::Ready(items)
                        if !items.iter().any(|item| item.task == externally_accepted.task && item.accepted_at.is_none()))
            })
        })
        .await;
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, _| shell.reset_project_event_consumer());
    });
    window.simulate_keystrokes("shift-tab");
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_keystrokes("enter");
    window.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    window.condition(&shell, |shell, _| shell.project_home.as_ref().is_some_and(|home| {
        home.completed_work_offset == 0 && matches!(&home.completed_work, crate::project_home::ProjectHomeSection::Ready(items) if items.len() == 6)
    })).await;
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell.refresh_completed_work(cx);
            shell.refresh_completed_work(cx);
            assert!(shell.completed_work_refresh_pending);
            assert!(matches!(
                shell.project_home.as_ref().unwrap().completed_work,
                crate::project_home::ProjectHomeSection::Ready(_)
            ));
            shell.load_completed_work_page(0, cx);
            assert!(!shell.completed_work_refresh_pending);
            shell.refresh_completed_work(cx);
            assert!(shell.completed_work_refresh_pending);
            assert!(matches!(
                shell.project_home.as_ref().unwrap().completed_work,
                crate::project_home::ProjectHomeSection::Loading
            ));
            let selection = shell.project_home.as_ref().unwrap().selection;
            shell.request_project_home_load(cx);
            assert_ne!(shell.project_home.as_ref().unwrap().selection, selection);
            assert!(shell.completed_work_task.is_none());
            assert!(!shell.completed_work_refresh_pending);
        });
    });
    window.condition(&shell, |shell, _| shell.project_home.as_ref().is_some_and(|home| {
        matches!(&home.completed_work, crate::project_home::ProjectHomeSection::Ready(items) if items.len() == 6)
    })).await;
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .expect("Runtime drains after the acceptance action test");
}

#[gpui::test]
fn sidebar_opens_seat_by_identity_after_roster_reorders(test_cx: &mut gpui::TestAppContext) {
    use crate::sidebar::SidebarEvent;
    use crate::view_model::{CaptureState, fixture_snapshot};

    test_cx.update(crate::theme::init_test_app);
    let (harness, window) = test_cx.add_window_view(shell_harness_view);
    let (sidebar, selected) = window.update(|_, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, _| {
            shell.snapshot = fixture_snapshot(CaptureState::Populated);
            let selected = shell.snapshot.seats[4].seat;
            shell.snapshot.seats.reverse();
            (shell.sidebar.clone(), selected)
        })
    });
    window.update(|_, cx| {
        sidebar.update(cx, |_, cx| cx.emit(SidebarEvent::OpenSeat(selected)));
    });
    window.run_until_parked();
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, _| {
            let seat = shell
                .selected_index
                .and_then(|index| shell.snapshot.seats.get(index));
            assert_eq!(seat.map(|seat| seat.seat), Some(selected));
            shell.snapshot.seats.retain(|seat| seat.seat != selected);
            shell.selected_index = None;
        });
        sidebar.update(cx, |_, cx| cx.emit(SidebarEvent::OpenSeat(selected)));
    });
    window.run_until_parked();
    window.update(|_, cx| {
        assert!(harness.read(cx).shell.read(cx).selected_index.is_none());
    });
}

fn create_race_result(
    executor: &tokio::runtime::Runtime,
    runtime: &Runtime,
    store: &Store,
    project: ProjectId,
) -> hull_core::TaskId {
    let owner = SeatId::new();
    executor
        .block_on(runtime.create_seat(
            CommandId::new(),
            project,
            owner,
            "Owner".into(),
            "worker".into(),
        ))
        .unwrap();
    let task = hull_core::TaskId::new();
    executor
        .block_on(runtime.create_work(hull_core::CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Race result".into(),
            outcome: "Done".into(),
            done_condition: "Reviewed".into(),
            owner,
            source_revision: None,
        }))
        .unwrap();
    let run = hull_core::RunId::new();
    store
        .begin_run(&hull_runtime::NewRun {
            id: run,
            target: hull_core::RunTarget::Project { project, task },
            seat: owner,
            route_id: "test-route".into(),
            model: "test-model".into(),
        })
        .unwrap();
    store
        .declare_work_completed(
            CommandId::new(),
            task,
            run,
            hull_core::AttemptId::FIRST,
            owner,
            "Done".into(),
            Vec::new(),
        )
        .unwrap();
    task
}

#[gpui::test]
async fn deferred_palette_navigation_is_cancelled_on_destination_change(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let runtime = Runtime::new(store, root.path().join("artifacts"), vec![], vec![]).unwrap();
    let (project, _) = open_test_project(&executor, &runtime, root.path(), "Deferred lead");
    let data = runtime_data(runtime, &executor, project, "Deferred lead");
    test_cx.update(crate::theme::init_test_app);
    let (harness, window) = test_cx.add_window_view(shell_harness_view);
    let shell = window.update(|_, cx| harness.read(cx).shell.clone());
    let (mut started, release) = hold_request(project, RequestKind::Home);
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.runtime_data = Some(data);
            shell.destination = super::super::AppDestination::ProjectHome;
            shell.pending_lead_command = Some("/review".to_owned());
            shell.open_lead_chat(window, cx);
            assert_eq!(shell.pending_lead_chat, Some((project, shell.destination)));
        })
    });
    receive_with_window(&mut started, window).await;
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.set_destination(super::super::AppDestination::Settings, cx);
            assert!(shell.pending_lead_chat.is_none());
            assert!(shell.pending_lead_command.is_none());
        })
    });
    release.send(()).unwrap();
    window
        .condition(&shell, |shell, _| shell.project_home_task.is_none())
        .await;
    window.update(|_, cx| {
        let shell = shell.read(cx);
        assert_eq!(shell.destination, super::super::AppDestination::Settings);
        assert!(shell.pending_lead_command.is_none());
    });
}

#[gpui::test]
async fn deferred_palette_navigation_is_cancelled_on_project_change(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let runtime = Runtime::new(store, root.path().join("artifacts"), vec![], vec![]).unwrap();
    let (project, _) = open_test_project(&executor, &runtime, root.path(), "First");
    let (other, _) = open_test_project(&executor, &runtime, root.path(), "Second");
    let data = runtime_data(runtime, &executor, project, "First");
    test_cx.update(crate::theme::init_test_app);
    let (harness, window) = test_cx.add_window_view(shell_harness_view);
    let shell = window.update(|_, cx| harness.read(cx).shell.clone());
    let (mut started, release) = hold_request(project, RequestKind::Home);
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.runtime_data = Some(data);
            shell.destination = super::super::AppDestination::ProjectHome;
            shell.pending_lead_command = Some("/review".to_owned());
            shell.open_lead_chat(window, cx);
        })
    });
    receive_with_window(&mut started, window).await;
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.switch_project(other, "Second".to_owned(), false, cx);
            assert!(shell.pending_lead_chat.is_none());
            assert!(shell.pending_lead_command.is_none());
        })
    });
    release.send(()).unwrap();
    window
        .condition(&shell, |shell, _| shell.project_home_task.is_none())
        .await;
    window.update(|_, cx| {
        let shell = shell.read(cx);
        assert_eq!(shell.runtime_data.as_ref().unwrap().project(), other);
        assert!(shell.pending_lead_command.is_none());
    });
}

#[gpui::test]
async fn completed_work_requests_reject_stale_home_and_cancelled_pages(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let runtime =
        Runtime::new(store.clone(), root.path().join("artifacts"), vec![], vec![]).unwrap();
    let (project, _) = open_test_project(&executor, &runtime, root.path(), "Request races");
    let task = create_race_result(&executor, &runtime, &store, project);
    let data = runtime_data(runtime.clone(), &executor, project, "Request races");
    test_cx.update(crate::theme::init_test_app);
    let (harness, window) = test_cx.add_window_view(shell_harness_view);
    let shell = window.update(|_, cx| harness.read(cx).shell.clone());
    let (mut home_started, home_release) = hold_request(project, RequestKind::Home);
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.runtime_data = Some(data.clone());
            shell.destination = super::super::AppDestination::ProjectHome;
            shell.request_project_home_load(cx);
        })
    });
    receive_with_window(&mut home_started, window).await;
    let (mut page_started, page_release) = hold_request(project, RequestKind::Page);
    window.update(|_, cx| shell.update(cx, |shell, cx| shell.load_completed_work_page(0, cx)));
    receive_with_window(&mut page_started, window).await;
    executor.block_on(data.accept_completed_work(task)).unwrap();
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.refresh_completed_work(cx);
            shell.refresh_completed_work(cx);
            assert!(shell.completed_work_refresh_pending);
        })
    });
    home_release.send(()).unwrap();
    window
        .condition(&shell, |shell, _| shell.project_home_task.is_none())
        .await;
    assert!(window.update(|_, cx| matches!(
        shell.read(cx).project_home.as_ref().unwrap().completed_work,
        crate::project_home::ProjectHomeSection::Loading
    )));
    page_release.send(()).unwrap();
    window
        .condition(&shell, |shell, _| {
            shell.project_home.as_ref().is_some_and(|home| {
                matches!(&home.completed_work, crate::project_home::ProjectHomeSection::Ready(items)
            if items.iter().any(|item| item.task == task && item.accepted_at.is_some()))
            })
        })
        .await;

    assert_cancelled_page_requests(window, &shell, project, task).await;
    window.update(|_, cx| shell.update(cx, |shell, _| shell.reset_project_event_consumer()));
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

async fn assert_cancelled_page_requests(
    window: &mut gpui::VisualTestContext,
    shell: &gpui::Entity<super::super::AppShell>,
    project: ProjectId,
    task: hull_core::TaskId,
) {
    let (mut old_started, old_release) = hold_request(project, RequestKind::Page);
    window.update(|_, cx| shell.update(cx, |shell, cx| shell.load_completed_work_page(0, cx)));
    receive_with_window(&mut old_started, window).await;
    window.update(|_, cx| shell.update(cx, |shell, cx| shell.load_completed_work_page(5, cx)));
    window.run_until_parked();
    assert!(
        old_release.send(()).is_err(),
        "superseded page request is cancelled"
    );
    window.condition(shell, |shell, _| shell.project_home.as_ref().is_some_and(|home| {
        home.completed_work_offset == 5 && matches!(&home.completed_work, crate::project_home::ProjectHomeSection::Ready(items) if items.is_empty())
    })).await;

    let (mut old_started, old_release) = hold_request(project, RequestKind::Page);
    window.update(|_, cx| shell.update(cx, |shell, cx| shell.load_completed_work_page(0, cx)));
    receive_with_window(&mut old_started, window).await;
    let old_selection =
        window.update(|_, cx| shell.read(cx).project_home.as_ref().unwrap().selection);
    window.update(|_, cx| shell.update(cx, |shell, cx| shell.request_project_home_load(cx)));
    window.run_until_parked();
    assert!(
        old_release.send(()).is_err(),
        "selection change cancels the old page"
    );
    window
        .condition(shell, |shell, _| {
            shell.project_home.as_ref().is_some_and(|home| {
        home.selection != old_selection && home.completed_work_offset == 0
            && matches!(&home.completed_work, crate::project_home::ProjectHomeSection::Ready(items)
                if items.iter().any(|item| item.task == task && item.accepted_at.is_some()))
    })
        })
        .await;
}

#[gpui::test]
async fn project_events_coalesce_result_reads_and_cancel_them_on_project_switch(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let runtime = Runtime::new(store, root.path().join("artifacts"), vec![], vec![]).unwrap();
    let (project_a, _) = open_test_project(&executor, &runtime, root.path(), "Project A");
    let (project_b, _) = open_test_project(&executor, &runtime, root.path(), "Project B");
    let data = runtime_data(runtime.clone(), &executor, project_a, "Project A");
    let (reads_a, mut observed_a) = mpsc::unbounded_channel();
    let (reads_b, mut observed_b) = mpsc::unbounded_channel();
    {
        let mut observers = PAGE_OBSERVERS.get_or_init(Default::default).lock().unwrap();
        observers.insert(project_a, reads_a);
        observers.insert(project_b, reads_b);
    }
    test_cx.update(crate::theme::init_test_app);
    let (harness, window) = test_cx.add_window_view(shell_harness_view);
    let shell = window.update(|_, cx| harness.read(cx).shell.clone());
    let (page_started, page_release) = hold_request(project_a, RequestKind::Page);
    window.update(|_, cx| {
        shell.update(cx, |shell, _| {
            shell.runtime_data = Some(data.clone());
            shell.destination = super::super::AppDestination::ProjectHome;
            let mut home = crate::project_home::ProjectHomeModel::new(
                ProjectSelection::new(project_a, CommandId::new()),
                "Project A",
            );
            home.completed_work = crate::project_home::ProjectHomeSection::Ready(Vec::new());
            shell.project_home = Some(home);
        })
    });
    let mut race = EventReadRace {
        executor: &executor,
        runtime: &runtime,
        projects: (project_a, project_b),
        observed_a: &mut observed_a,
        observed_b: &mut observed_b,
    };
    assert_coalesced_reads(window, &shell, &mut race, page_started, page_release).await;
    assert_project_switch_cancels_read(window, &shell, &mut race).await;
    window.update(|_, cx| shell.update(cx, |shell, _| shell.reset_project_event_consumer()));
    let mut observers = PAGE_OBSERVERS.get_or_init(Default::default).lock().unwrap();
    observers.remove(&project_a);
    observers.remove(&project_b);
    drop(observers);
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

struct EventReadRace<'a> {
    executor: &'a tokio::runtime::Runtime,
    runtime: &'a Runtime,
    projects: (ProjectId, ProjectId),
    observed_a: &'a mut mpsc::UnboundedReceiver<()>,
    observed_b: &'a mut mpsc::UnboundedReceiver<()>,
}

async fn assert_coalesced_reads(
    window: &mut gpui::VisualTestContext,
    shell: &gpui::Entity<super::super::AppShell>,
    race: &mut EventReadRace<'_>,
    mut page_started: mpsc::UnboundedReceiver<()>,
    page_release: tokio::sync::oneshot::Sender<()>,
) {
    let project_a = race.projects.0;
    for index in 0..4 {
        race.executor
            .block_on(race.runtime.rename_project(
                CommandId::new(),
                project_a,
                format!("Project A {index}"),
            ))
            .unwrap();
        window.update(|_, cx| shell.update(cx, |shell, cx| shell.refresh_completed_work(cx)));
        if index == 0 {
            receive_with_window(&mut page_started, window).await;
            receive_with_window(race.observed_a, window).await;
        }
    }
    assert!(
        race.observed_a.try_recv().is_err(),
        "the burst must not restart the held read"
    );
    assert!(window.update(|_, cx| {
        let shell = shell.read(cx);
        shell.completed_work_refresh_pending
            && matches!(
                shell.project_home.as_ref().unwrap().completed_work,
                crate::project_home::ProjectHomeSection::Ready(_)
            )
    }));
    page_release.send(()).unwrap();
    receive_with_window(race.observed_a, window).await;
    window
        .condition(shell, |shell, _| shell.completed_work_task.is_none())
        .await;
    assert!(
        race.observed_a.try_recv().is_err(),
        "the burst requires only one trailing read"
    );
}

async fn assert_project_switch_cancels_read(
    window: &mut gpui::VisualTestContext,
    shell: &gpui::Entity<super::super::AppShell>,
    race: &mut EventReadRace<'_>,
) {
    let project_a = race.projects.0;
    let project_b = race.projects.1;
    let (mut old_started, old_release) = hold_request(project_a, RequestKind::Page);
    race.executor
        .block_on(race.runtime.rename_project(
            CommandId::new(),
            project_a,
            "Project A again".into(),
        ))
        .unwrap();
    window.update(|_, cx| shell.update(cx, |shell, cx| shell.refresh_completed_work(cx)));
    receive_with_window(&mut old_started, window).await;
    receive_with_window(race.observed_a, window).await;
    let (mut home_started, home_release) = hold_request(project_b, RequestKind::Home);
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.switch_project(project_b, "Project B".into(), false, cx)
        })
    });
    receive_with_window(&mut home_started, window).await;
    assert!(
        old_release.send(()).is_err(),
        "switching projects cancels A's held response"
    );
    home_release.send(()).unwrap();
    window
        .condition(shell, |shell, _| {
            shell.project_home.as_ref().is_some_and(|home| {
                home.project == project_b
                    && matches!(
                        home.completed_work,
                        crate::project_home::ProjectHomeSection::Ready(_)
                    )
            })
        })
        .await;
    window.run_until_parked();
    assert!(race.observed_a.try_recv().is_err());
    assert!(
        race.observed_b.try_recv().is_err(),
        "A's response must not refresh B"
    );
}
