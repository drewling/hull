use crate::shell::{ProjectSelection, completed_results::CompletedResultsPage};
use crate::sidebar::PROJECT_PAGE_SIZE;
use crate::test_wait::RealCondition as _;
use gpui::{AppContext as _, IntoElement, ParentElement, Render, Styled};
use hull_core::{CommandId, DecisionId, ProjectId, Scope, SeatId};
use hull_runtime::{Runtime, ShutdownMode};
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

#[cfg(feature = "offscreen-capture")]
#[gpui::test]
async fn project_home_loading_capture_survives_event_refresh(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let executor = event_executor();
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
    let project = open_test_project(&executor, &runtime, root.path(), "Capture project");
    let data = runtime_data(runtime, &executor, project, "Capture project");
    test_cx.update(crate::theme::init_test_app);
    let (harness, window) = test_cx.add_window_view(shell_harness_view);
    wait_for_shell_restore(&harness, window).await;
    window.update(|window, cx| {
        cx.set_global(crate::offscreen_capture::CaptureScenario {
            project_home: Some(crate::offscreen_capture::ProjectHomeState::Loading),
            ..Default::default()
        });
        harness.read(cx).shell.clone().update(cx, |shell, cx| {
            shell.runtime_data = Some(data.clone());
            shell.request_project_home_load(cx);
            shell.refresh_change_home(data, window.window_handle(), cx);
            assert!(shell.project_home_task.is_none());
            assert!(matches!(
                shell.project_home.as_ref().unwrap().active_work,
                crate::project_home::ProjectHomeSection::Loading
            ));
            assert!(matches!(
                shell.completed_results.as_ref().unwrap().read(cx).items,
                CompletedResultsPage::Loading
            ));
        });
    });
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
    _scratch: tempfile::TempDir,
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
) -> ProjectId {
    let project = ProjectId::new();
    let project_root = root.join(project.as_uuid().to_string());
    std::fs::create_dir_all(&project_root).expect("project root exists");
    executor
        .block_on(runtime.create_project(project, name.to_owned(), project_root))
        .expect("project is created in the Runtime");
    project
}

fn shell_harness_view(
    window: &mut gpui::Window,
    cx: &mut gpui::Context<EventConsumerHarness>,
) -> EventConsumerHarness {
    let scratch = tempfile::tempdir().expect("scratch shell data");
    let shell_path =
        super::super::startup_tests::controlled_shell(scratch.path(), "exec /bin/sh -c \"$3\"");
    let launch = super::super::startup_tests::scratch_launch(scratch.path(), &shell_path);
    EventConsumerHarness {
        shell: cx.new(|cx| super::super::AppShell::new(window, cx, launch)),
        _scratch: scratch,
    }
}

async fn wait_for_shell_restore(
    harness: &gpui::Entity<EventConsumerHarness>,
    window: &mut gpui::VisualTestContext,
) {
    let shell = window.update(|_, cx| harness.read(cx).shell.clone());
    window
        .real_condition(&shell, "scratch shell restored", |shell, _| {
            shell.runtime_host.is_some() && shell.destination_restore_finished
        })
        .await;
    window.update(|_, cx| {
        shell.update(cx, |shell, _| {
            // These tests install their own RuntimeProjectData after normal startup.
            drop(shell.run_change_task.take());
            drop(shell.runtime_host.take());
        });
    });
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
        |inbox, _| crate::decisions_view::tests::has_row(inbox, decision),
    )
    .await;
}

async fn wait_for_inbox_count(
    window: &mut gpui::VisualTestContext,
    harness: &gpui::Entity<EventConsumerHarness>,
    phase: &'static str,
    expected: crate::decisions::InboxCountState,
) {
    let count = window.update(|_, cx| {
        harness
            .read(cx)
            .shell
            .read(cx)
            .workspace_inbox_count
            .clone()
    });
    window
        .real_condition(&count, phase, |count, _| count.state == expected)
        .await;
}

fn event_executor() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("Runtime executor starts")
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

#[gpui::test]
async fn app_shell_decision_event_refreshes_mounted_inbox_and_preserves_loaded_rows(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    use crate::runtime_data::test_support::{ask_routed_question, routed_question_runtime_fixture};
    let (_root, runtime, executor, data) = routed_question_runtime_fixture();
    let project = data.project();
    let first_decision = ask_routed_question(&data).answer.decision;
    test_cx.update(crate::theme::init_test_app);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let mounted = slot.clone();
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let harness = cx.new(|cx| shell_harness_view(window, cx));
        *mounted.borrow_mut() = Some(harness.clone());
        gpui_kit::base::Root::new(harness, window, cx)
    });
    let harness = slot.borrow().clone().expect("mounted shell harness");
    wait_for_shell_restore(&harness, window).await;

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
    let second_decision = ask_routed_question(&data).answer.decision;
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
        assert!(crate::decisions_view::tests::has_row(inbox, first_decision));
        assert!(crate::decisions_view::tests::has_row(
            inbox,
            second_decision
        ));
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
    use crate::runtime_data::test_support::{ask_routed_question, routed_question_runtime_fixture};
    let (_root, runtime, executor, data) = routed_question_runtime_fixture();
    let project = data.project();
    let first = ask_routed_question(&data).answer.decision;
    for _ in 1..11 {
        let _ = ask_routed_question(&data);
    }
    test_cx.update(crate::theme::init_test_app);
    let mounted = std::rc::Rc::new(std::cell::RefCell::new(None));
    let capture = mounted.clone();
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let harness = cx.new(|cx| shell_harness_view(window, cx));
        *capture.borrow_mut() = Some(harness.clone());
        gpui_kit::base::Root::new(harness, window, cx)
    });
    let harness = mounted.borrow().clone().expect("mounted shell harness");
    wait_for_shell_restore(&harness, window).await;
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
        "initial workspace Inbox count in fixture",
        crate::decisions::InboxCountState::Ready(11),
    )
    .await;
    let held = crate::runtime_data::test_support::occupy_read_slots(&data, window).await;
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
        |inbox, _| crate::decisions_view::tests::has_row(inbox, first),
    )
    .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Couldn’t load the Inbox."))
        );
    });
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn decision_notifications_baseline_deduplicate_and_rebaseline(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    use crate::runtime_data::test_support::{ask_routed_question, routed_question_runtime_fixture};
    let (_root, runtime, executor, project_data) = routed_question_runtime_fixture();
    let project = project_data.project();
    ask_routed_question(&project_data);
    let data = project_data.host_data();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_app_identity("com.example.hull-test", "Hull test");
    });
    let (harness, window) = test_cx.add_window_view(shell_harness_view);
    wait_for_shell_restore(&harness, window).await;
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
    let decision = ask_routed_question(&project_data).answer.decision;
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
    ask_routed_question(&project_data);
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
    let notifications = window.shown_system_notifications();
    let [notification] = notifications.as_slice() else {
        panic!("expected one newly actionable question, no duplicate or rebaseline replay");
    };
    window.update(|_, cx| {
        shell.update(cx, |shell, _| {
            shell.runtime_data = Some(data.for_project(project, "Notifications"));
        });
    });
    window.simulate_system_notification_response(gpui::SystemNotificationResponse {
        tag: notification.tag.clone(),
        action_id: None,
    });
    window
        .condition(&shell, |shell, _| {
            shell.destination == super::super::AppDestination::ProjectInbox(project)
                && shell.inbox.is_some()
        })
        .await;
    let inbox = window.update(|_, cx| shell.read(cx).inbox.clone().unwrap());
    window
        .condition(&inbox, |inbox, _| {
            crate::decisions_view::tests::has_row(inbox, decision)
                && crate::decisions_view::tests::selected_is(inbox, decision)
        })
        .await;
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
#[ignore = "CI-only startup Inbox count timeout; follow-up qitem-hull-ci-inbox-count-startup-followup"]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises startup, membership refresh and scope changes in one mounted workspace."
)]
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
    use crate::runtime_data::test_support::{
        ask_routed_question, routed_question_provider, scripted_host_runtime,
    };
    let project = ProjectId::new();
    let runtime = executor.block_on(async {
        let runtime = scripted_host_runtime(root.path(), routed_question_provider()).await;
        for index in 0..PROJECT_PAGE_SIZE {
            let project_root = root.path().join(format!("filler-{index:03}"));
            std::fs::create_dir_all(&project_root).expect("filler root exists");
            runtime
                .create_project(ProjectId::new(), format!("Filler {index:03}"), project_root)
                .await
                .expect("filler project is persisted");
        }
        let project_root = root.path().join(project.as_uuid().to_string());
        std::fs::create_dir_all(&project_root).unwrap();
        runtime
            .create_project(project, "Global Inbox".into(), project_root)
            .await
            .unwrap();
        runtime
    });
    let data = runtime_data(runtime.clone(), &executor, project, "Global Inbox");
    let decisions: Vec<_> = (0..110).map(|_| ask_routed_question(&data)).collect();
    test_cx.update(crate::theme::init_test_app);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let mounted = slot.clone();
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let harness = cx.new(|cx| shell_harness_view(window, cx));
        *mounted.borrow_mut() = Some(harness.clone());
        gpui_kit::base::Root::new(harness, window, cx)
    });
    let harness = slot.borrow().clone().expect("mounted shell harness");
    wait_for_shell_restore(&harness, window).await;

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
        "workspace Inbox count after startup",
        crate::decisions::InboxCountState::Ready(110),
    )
    .await;

    let sidebar = window.update(|_, cx| harness.read(cx).shell.read(cx).sidebar.clone());
    window
        .real_condition(&sidebar, "first sidebar project page", |sidebar, _| {
            sidebar.next_offset.is_some()
        })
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

    executor.block_on(async {
        for answer in decisions.into_iter().take(5) {
            runtime.answer_decision(answer).await.unwrap();
        }
    });
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| shell.refresh_inbox_count(cx));
    });

    wait_for_inbox_count(
        window,
        &harness,
        "workspace Inbox count after answering five questions",
        crate::decisions::InboxCountState::Ready(105),
    )
    .await;

    window.update(|window, cx| {
        let shell_entity = harness.read(cx).shell.clone();
        shell_entity.update(cx, |shell, cx| shell.enter_inbox(window, cx));
    });
    assert_eq!(
        window.update(|_, cx| harness
            .read(cx)
            .shell
            .read(cx)
            .workspace_inbox_count
            .read(cx)
            .state),
        crate::decisions::InboxCountState::Loading,
        "re-entering Inbox starts a fresh full-membership count"
    );
    wait_for_inbox_count(
        window,
        &harness,
        "workspace Inbox count after entering Inbox",
        crate::decisions::InboxCountState::Ready(105),
    )
    .await;

    let (inbox, other_project) = window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(shell.destination == super::super::AppDestination::Inbox);
        let listed = shell.sidebar.read(cx).projects();
        assert!(listed.iter().all(|item| item.id != project));
        let inbox = shell.inbox.as_ref().expect("workspace Inbox mounted");
        assert_eq!(
            inbox.read(cx).inbox_count(cx),
            crate::decisions::InboxCountState::Ready(105)
        );
        (inbox.clone(), listed.first().expect("filler project").id)
    });
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell.enter_project_inbox(other_project, window, cx)
        });
    });
    window
        .real_condition(
            &inbox,
            "project Inbox count resolves independently",
            |inbox, cx| inbox.inbox_count(cx) == crate::decisions::InboxCountState::Ready(0),
        )
        .await;
    wait_for_inbox_count(
        window,
        &harness,
        "workspace Inbox count while a project Inbox is open",
        crate::decisions::InboxCountState::Ready(105),
    )
    .await;
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| shell.enter_inbox(window, cx));
    });
    window
        .real_condition(
            &inbox,
            "workspace Inbox restores the shared count",
            |inbox, cx| inbox.inbox_count(cx) == crate::decisions::InboxCountState::Ready(105),
        )
        .await;
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .expect("Runtime drains after global Inbox refresh");
}

fn completed_results_fixture(
    data: crate::runtime_data::RuntimeProjectData,
    selection: ProjectSelection,
    items: CompletedResultsPage,
    offset: usize,
    window: gpui::AnyWindowHandle,
    cx: &mut gpui::App,
) -> gpui::Entity<super::super::completed_results::CompletedResults> {
    cx.new(|cx| {
        let mut results =
            super::super::completed_results::CompletedResults::new(data, selection, window, cx);
        results.items = items;
        results.offset = offset;
        results.sync_load_toast(cx);
        results
    })
}

fn assert_focused_result_status(window: &gpui::Window, label: &str) {
    assert!(
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .any(|snapshot| {
                snapshot.role() == Some(gpui::Role::Status)
                    && snapshot.label() == Some(label)
                    && snapshot.focused() == Some(true)
            })
    );
}

async fn retry_failed_completed_page(
    window: &mut gpui::VisualTestContext,
    shell: &gpui::Entity<super::super::AppShell>,
    offset: usize,
) {
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell
                .completed_results
                .as_ref()
                .unwrap()
                .update(cx, |results, cx| {
                    results.offset = offset;
                    results.items = CompletedResultsPage::Failed(std::rc::Rc::new(()));
                    results.sync_load_toast(cx);
                    cx.notify();
                });
        });
        window.draw(cx).clear(cx);
    });
    let (project, results) = window.update(|_, cx| {
        let shell = shell.read(cx);
        (
            shell.project_home.as_ref().unwrap().project,
            shell.completed_results.clone().unwrap(),
        )
    });
    let retry = window.debug_bounds("retry-completed-results").unwrap();
    window.update(|window, cx| {
        use gpui::InputEvent as _;
        let position = retry.center();
        let modifiers = gpui::Modifiers::default();
        window.dispatch_event(
            gpui::MouseDownEvent {
                position,
                button: gpui::MouseButton::Left,
                modifiers,
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        let replacement = std::rc::Rc::new(());
        results.update(cx, |results, cx| {
            results.items = CompletedResultsPage::Failed(replacement.clone());
            results.sync_load_toast(cx);
        });
        let title_focus = shell.read(cx).project_home_title_focus.clone();
        title_focus.focus(window, cx);
        window.dispatch_event(
            gpui::MouseUpEvent {
                position,
                button: gpui::MouseButton::Left,
                modifiers,
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
        assert!(title_focus.is_focused(window));
        assert!(
            matches!(&results.read(cx).items, CompletedResultsPage::Failed(current)
            if std::rc::Rc::ptr_eq(current, &replacement))
        );
        window.draw(cx).clear(cx);
    });
    window.run_until_parked();
    let retry = window.debug_bounds("retry-completed-results").unwrap();
    let (mut started, release) = hold_request(project, RequestKind::Page);
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    receive_with_window(&mut started, window).await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert_focused_result_status(window, "Loading results…");
    });
    release.send(()).unwrap();
    window.condition(&results, |results, _| {
        results.offset == offset
            && matches!(&results.items, CompletedResultsPage::Ready(items) if items.items.is_empty())
    }).await;
    window.update(|_, cx| {
        assert!(matches!(
            shell.read(cx).project_home.as_ref().unwrap().pods,
            crate::project_home::ProjectHomeSection::Ready(_)
        ));
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            shell
                .read(cx)
                .completed_results
                .as_ref()
                .unwrap()
                .read(cx)
                .focus
                .is_focused(window)
        );
        assert_focused_result_status(window, "No more results");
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
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
    let project = open_test_project(&executor, &runtime, root.path(), "Inbox link");
    let data = runtime_data(runtime.clone(), &executor, project, "Inbox link");
    test_cx.update(crate::theme::init_test_app);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let mounted = slot.clone();
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let harness = cx.new(|cx| shell_harness_view(window, cx));
        *mounted.borrow_mut() = Some(harness.clone());
        gpui_kit::base::Root::new(harness, window, cx)
    });
    let harness = slot.borrow().clone().expect("mounted shell harness");
    wait_for_shell_restore(&harness, window).await;
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell.runtime_data = Some(data);
            shell.snapshot.project_name = Some(
                shell
                    .runtime_data
                    .as_ref()
                    .unwrap()
                    .project_name()
                    .to_owned(),
            );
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
#[expect(
    clippy::too_many_lines,
    reason = "Exercises failed and successful Retry on the same mounted project."
)]
async fn unavailable_project_folder_keeps_one_retry_and_restores_work(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::project_home::{ProjectHomeSection, ProjectRootRecoveryFeedback};
    const RETRY: &str = "retry-project-root-recovery";

    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let executor = event_executor();
    use crate::runtime_data::test_support::{
        ask_routed_question, routed_question_provider, scripted_host_runtime,
    };
    let runtime = executor.block_on(scripted_host_runtime(
        root.path(),
        routed_question_provider(),
    ));
    let project = open_test_project(&executor, &runtime, root.path(), "Folder recovery");
    let fixture = runtime_data(runtime.clone(), &executor, project, "Folder recovery");
    let _ = ask_routed_question(&fixture);
    let folder = root.path().join(project.as_uuid().to_string());
    let moved = root.path().join("moved-project");
    std::fs::rename(&folder, &moved).unwrap();
    std::fs::write(&folder, "not a directory").unwrap();
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Folder recovery",
        root.path().to_path_buf(),
    );
    test_cx.update(crate::theme::init_test_app);
    let (harness, window) = test_cx.add_window_view(shell_harness_view);
    wait_for_shell_restore(&harness, window).await;
    let shell = window.update(|_, cx| harness.read(cx).shell.clone());
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.runtime_data = Some(data);
            shell.destination = super::super::AppDestination::ProjectHome;
            shell.request_project_home_load(cx);
        })
    });
    window.condition(&shell, |shell, _| shell.project_home.as_ref().is_some_and(|home| {
        home.shows_unavailable_folder_recovery()
            && matches!(&home.active_work, ProjectHomeSection::Ready(work) if !work.items.is_empty())
    })).await;
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(window.debug_bounds("project-root-sidebar-status").is_none());
    assert!(window.debug_bounds("active-work-status-Paused").is_none());
    let retry = window.debug_bounds(RETRY).expect("persistent folder Retry");
    window.update(|window, cx| {
        use gpui::InputEvent as _;
        let position = retry.center();
        let modifiers = gpui::Modifiers::default();
        window.dispatch_event(
            gpui::MouseDownEvent {
                position,
                button: gpui::MouseButton::Left,
                modifiers,
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        let selection = shell.update(cx, |shell, _| {
            let home = shell.project_home.as_mut().unwrap();
            let selection = home.selection;
            home.selection = ProjectSelection::new(project, hull_core::CommandId::new());
            selection
        });
        let title_focus = shell.read(cx).project_home_title_focus.clone();
        title_focus.focus(window, cx);
        window.dispatch_event(
            gpui::MouseUpEvent {
                position,
                button: gpui::MouseButton::Left,
                modifiers,
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
        shell.update(cx, |shell, _| {
            let home = shell.project_home.as_mut().unwrap();
            assert_eq!(
                home.root_recovery_feedback,
                ProjectRootRecoveryFeedback::Idle
            );
            home.selection = selection;
        });
    });
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    window
        .condition(&shell, |shell, _| {
            shell.project_home.as_ref().is_some_and(|home| {
                home.root_recovery_feedback == ProjectRootRecoveryFeedback::StillUnavailable
            })
        })
        .await;
    window.update(|window, cx| window.draw(cx).clear(cx));
    std::fs::remove_file(&folder).unwrap();
    std::fs::rename(&moved, &folder).unwrap();
    assert!(window.debug_bounds(RETRY).is_some());
    let mut retry_focused = false;
    for _ in 0..30 {
        retry_focused = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            if gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Retry") && item.focused() == Some(true))
            {
                return true;
            }
            window.focus_next(cx);
            false
        });
        if retry_focused {
            break;
        }
    }
    assert!(retry_focused, "folder Retry is keyboard reachable");
    let keystroke = gpui::Keystroke::parse("enter").unwrap();
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(gpui::KeyUpEvent { keystroke });
    window
        .condition(&shell, |shell, _| {
            shell.project_home.as_ref().is_some_and(|home| {
                home.project == project
                    && home.root_recovery_issue.is_none()
                    && matches!(&home.active_work, ProjectHomeSection::Ready(work)
                if work.items.iter().any(|item| item.title == "Choose a route"))
            })
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(shell.read(cx).project_home_title_focus.is_focused(window));
    });
    assert!(window.debug_bounds(RETRY).is_none());
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            let home = shell.project_home.as_mut().unwrap();
            home.root_recovery_issue = Some(crate::runtime_data::ProjectRecoveryIssue::MissingRoot);
            home.root_recovery_path = None;
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    assert!(
        window
            .debug_bounds("project-root-missing-path-notice")
            .is_some()
    );
    assert!(
        window.debug_bounds(RETRY).is_none(),
        "no saved path must not offer Retry"
    );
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
    let executor = event_executor();
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
    let project = open_test_project(&executor, &runtime, root.path(), "Results retry");
    let data = runtime_data(runtime.clone(), &executor, project, "Results retry");
    test_cx.update(crate::theme::init_test_app);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let harness = cx.new(|cx| shell_harness_view(window, cx));
        *capture.borrow_mut() = Some(harness.clone());
        let shell = harness.read(cx).shell.clone();
        gpui_kit::base::Root::new(shell, window, cx)
    });
    let harness = slot.borrow().clone().unwrap();
    wait_for_shell_restore(&harness, window).await;
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    window.update(|_, cx| {
        let shell_entity = harness.read(cx).shell.clone();
        shell_entity.update(cx, |shell, cx| {
            shell.runtime_data = Some(data);
            shell.snapshot.project_name = Some(
                shell
                    .runtime_data
                    .as_ref()
                    .unwrap()
                    .project_name()
                    .to_owned(),
            );
            shell.destination = super::super::AppDestination::ProjectHome;
            let mut home = crate::project_home::ProjectHomeModel::new(
                ProjectSelection::new(project, CommandId::new()),
                "Results retry",
            );
            home.pods = crate::project_home::ProjectHomeSection::Ready(Vec::new());
            let selection = home.selection;
            shell.completed_results = Some(completed_results_fixture(
                shell.runtime_data.clone().unwrap(),
                selection,
                CompletedResultsPage::Failed(std::rc::Rc::new(())),
                5,
                shell.window_handle,
                cx,
            ));
            shell.project_home = Some(home);
            cx.notify();
        });
    });
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert_eq!(
            snapshots
                .iter()
                .filter(|snapshot| snapshot.label() == Some("Couldn’t load completed results."))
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
async fn completed_results_retry_loads_the_failed_next_page_without_accepting(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let executor = event_executor();
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
    let project = open_test_project(&executor, &runtime, root.path(), "Results paging");
    let owner = SeatId::new();
    executor
        .block_on(runtime.create_seat(project, owner, "Worker".into(), "worker".into()))
        .unwrap();
    for index in 0..7 {
        executor
            .block_on(runtime.create_work(hull_core::CreateWorkInput {
                task: hull_core::TaskId::new(),
                scope: Scope::of_project(project),
                title: format!("Result {index}"),
                outcome: "Synthetic result".into(),
                done_condition: "Reviewed".into(),
                owner,
            }))
            .unwrap();
    }
    let connection = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    connection
        .execute("UPDATE tasks SET state='completed'", [])
        .unwrap();
    let bad: String = connection
        .query_row(
            "SELECT id FROM tasks WHERE project_id=?1 AND state='completed' \
             ORDER BY accepted_at IS NOT NULL, outcome_declared_at DESC, id DESC LIMIT 1 OFFSET 6",
            [project.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    connection
        .execute_batch("PRAGMA ignore_check_constraints = ON")
        .unwrap();
    connection
        .execute("UPDATE tasks SET revision=0 WHERE id=?1", [&bad])
        .unwrap();
    let data = runtime_data(runtime.clone(), &executor, project, "Results paging");
    let first = executor
        .block_on(runtime.project_completed_work_page(project, 0))
        .unwrap();
    assert_eq!(first.items.len(), 5);
    assert_eq!(first.next_offset, Some(5));
    test_cx.update(crate::theme::init_test_app);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let harness = cx.new(|cx| shell_harness_view(window, cx));
        *capture.borrow_mut() = Some(harness.clone());
        let shell = harness.read(cx).shell.clone();
        gpui_kit::base::Root::new(shell, window, cx)
    });
    let harness = slot.borrow().clone().unwrap();
    wait_for_shell_restore(&harness, window).await;
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(1000.)));
    let results = window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        let results = shell.update(cx, |shell, cx| {
            shell.runtime_data = Some(data.clone());
            shell.snapshot.project_name = Some("Results paging".to_owned());
            shell.destination = super::super::AppDestination::ProjectHome;
            let selection = ProjectSelection::new(project, CommandId::new());
            shell.project_home = Some(crate::project_home::ProjectHomeModel::new(
                selection,
                "Results paging",
            ));
            let results = completed_results_fixture(
                data,
                selection,
                CompletedResultsPage::Ready(first.clone()),
                0,
                shell.window_handle,
                cx,
            );
            shell.completed_results = Some(results.clone());
            cx.notify();
            results
        });
        window.draw(cx).clear(cx);
        results
    });
    let more = window.debug_bounds("completed-results-next").unwrap();
    window.simulate_click(more.center(), gpui::Modifiers::default());
    window
        .real_condition(&results, "failed next result page", |results, _| {
            results.task.is_none()
        })
        .await;
    window.run_until_parked();
    window.update(|_, cx| {
        let results = results.read(cx);
        assert_eq!(results.offset, 0);
        assert!(
            matches!(&results.items, CompletedResultsPage::Ready(page) if page.items.len() == 5)
        );
    });
    let retry = window.debug_bounds("retry-completed-results").unwrap();
    connection
        .execute("UPDATE tasks SET revision=1 WHERE id=?1", [&bad])
        .unwrap();
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    window
        .real_condition(&results, "retry loads next result page", |results, _| {
            results.task.is_none()
                && results.offset == 5
                && matches!(&results.items, CompletedResultsPage::Ready(page) if page.items.len() == 2)
        })
        .await;
    let accepted: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM tasks WHERE accepted_at IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(accepted, 0, "retry must not accept a result");
    drop(connection);
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn mission_usage_toast_retry_is_inert_after_navigation(test_cx: &mut gpui::TestAppContext) {
    use crate::toast_stack::ToastWindowExt as _;
    let clock = test_cx.executor();
    clock.allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let harness = cx.new(|cx| shell_harness_view(window, cx));
        *capture.borrow_mut() = Some(harness.clone());
        let shell = harness.read(cx).shell.clone();
        gpui_kit::base::Root::new(shell, window, cx)
    });
    let harness = slot.borrow().clone().unwrap();
    wait_for_shell_restore(&harness, window).await;
    let project = ProjectId::new();
    let mission = hull_core::MissionId::new();
    let scope = Scope::new(project, Some(mission), None).unwrap();
    let shell = window.update(|_, cx| harness.read(cx).shell.clone());
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            let mut home = crate::project_home::ProjectHomeModel::new(
                ProjectSelection::new(project, CommandId::new()),
                "Scratch",
            );
            home.mission_usage_mission = Some(mission);
            home.mission_usage = crate::project_home::ProjectHomeSection::Failed(
                crate::runtime_data::ProjectLoadError::Busy,
            );
            shell.project_home = Some(home);
            shell.destination = super::super::AppDestination::ProjectScope(scope);
            shell.mission_usage_failure = Some(std::rc::Rc::new(()));
            shell.sync_mission_usage_toast(cx);
        })
    });
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert_eq!(window.toasts(cx).len(), 1);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Couldn’t load mission usage."))
        );
        let retry = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Retry"))
            .unwrap()
            .bounds()
            .center();
        use gpui::InputEvent as _;
        window.dispatch_event(
            gpui::MouseDownEvent {
                position: retry,
                button: gpui::MouseButton::Left,
                modifiers: gpui::Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        shell.update(cx, |shell, cx| {
            shell.set_destination(super::super::AppDestination::ProjectHome, cx)
        });
        window.dispatch_event(
            gpui::MouseUpEvent {
                position: retry,
                button: gpui::MouseButton::Left,
                modifiers: gpui::Modifiers::default(),
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
        assert!(shell.read(cx).mission_usage_task.is_none());
    });
    clock.advance_clock(Duration::from_secs(1));
    window.run_until_parked();
    window.update(|window, cx| {
        assert!(window.toasts(cx).is_empty());
        assert!(shell.read(cx).mission_usage_task.is_none());
    });
}

async fn complete_fixture_work(
    runtime: &Runtime,
    scope: Scope,
    task: hull_core::TaskId,
    owner: SeatId,
) {
    use hull_core::{ContentBlock, Message, MessageId, Role, RunId};
    let messages = vec![Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "Record the completed result".into(),
        }],
    )];
    let input = runtime
        .write_work_execution_input_artifact(scope.project(), task, messages.clone())
        .await
        .unwrap();
    runtime
        .set_work_execution_input(scope.project(), task, 0, input)
        .await
        .unwrap();
    runtime
        .generate(
            owner,
            hull_runtime::SeatMessageExecution {
                run: RunId::new(),
                work: Some((scope, task)),
                route: hull_runtime::RouteId::from("completed-result"),
                max_output_tokens: None,
            },
            messages,
            None,
        )
        .await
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
    use hull_runtime::testing::{ScriptedProvider, text_turn, tool_calls_turn};
    use hull_runtime::{ProviderId, ProviderRegistration, Route, RouteId, ToolRegistration};
    let project = ProjectId::new();
    let route = RouteId::from("completed-result");
    let provider_id = ProviderId::from("completed-result-fixture");
    let provider = ScriptedProvider::new(Vec::new()).with_responder(|turn, _| {
        // Each completion tool call is followed by a text-only landing turn.
        if turn % 2 == 1 {
            return text_turn("Result recorded");
        }
        let result = match turn / 2 {
            0 => "The feature is complete",
            1 => "The retry is complete",
            _ => "Done",
        };
        tool_calls_turn(&[(
            &format!("complete-{turn}"),
            "project.complete_work",
            serde_json::json!({"result": result}),
        )])
    });
    let runtime = executor
        .block_on(Runtime::open_with_tools(
            root.path(),
            vec![Route::new(
                route,
                provider_id.clone(),
                "https://example.invalid",
                "fixture",
                None,
            )],
            vec![ProviderRegistration {
                id: provider_id,
                name: "Completed result fixture".into(),
                adapter: std::sync::Arc::new(provider),
            }],
            vec![ToolRegistration::project_complete_work(project)],
            None,
        ))
        .unwrap();
    executor
        .block_on(runtime.create_project(
            project,
            "Completed result".into(),
            root.path().to_owned(),
        ))
        .unwrap();
    let owner = SeatId::new();
    executor
        .block_on(runtime.create_seat(
            project,
            owner,
            "Result owner".to_owned(),
            "worker".to_owned(),
        ))
        .expect("work owner is created");
    let task = hull_core::TaskId::new();
    executor
        .block_on(runtime.create_work(hull_core::CreateWorkInput {
            task,
            scope: Scope::new(project, None, None).expect("project scope is valid"),
            title: "Ship the result".to_owned(),
            outcome: "A durable result".to_owned(),
            done_condition: "The result is accepted".to_owned(),
            owner,
        }))
        .expect("work is created");
    executor.block_on(complete_fixture_work(
        &runtime,
        Scope::of_project(project),
        task,
        owner,
    ));

    let data = runtime_data(runtime.clone(), &executor, project, "Completed result");
    let result = executor
        .block_on(runtime.project_completed_work_page(project, 0))
        .expect("completed result loads");
    test_cx.update(crate::theme::init_test_app);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let harness = cx.new(|cx| shell_harness_view(window, cx));
        *capture.borrow_mut() = Some(harness.clone());
        let shell = harness.read(cx).shell.clone();
        gpui_kit::base::Root::new(shell, window, cx)
    });
    let harness = slot.borrow().clone().unwrap();
    wait_for_shell_restore(&harness, window).await;
    let original_size = window.update(|window, _| window.viewport_size());
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(900.)));
    window.update(|window, cx| {
        let shell_entity = harness.read(cx).shell.clone();
        shell_entity.update(cx, |shell, cx| {
            shell.runtime_data = Some(data.clone());
            shell.snapshot.project_name = Some(
                shell
                    .runtime_data
                    .as_ref()
                    .unwrap()
                    .project_name()
                    .to_owned(),
            );
            shell.destination = super::super::AppDestination::ProjectHome;
            shell.project_home = Some(crate::project_home::ProjectHomeModel::new(
                ProjectSelection::new(project, CommandId::new()),
                "Completed result",
            ));
            let selection = shell.project_home.as_ref().unwrap().selection;
            shell.completed_results = Some(completed_results_fixture(
                data.clone(),
                selection,
                CompletedResultsPage::Ready(result.clone()),
                0,
                shell.window_handle,
                cx,
            ));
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

    let shell = window.update(|_, cx| harness.read(cx).shell.clone());
    let results = window.update(|_, cx| shell.read(cx).completed_results.clone().unwrap());
    let connection = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    connection
        .execute(
            "UPDATE tasks SET accepted_at = 'invalid' WHERE id = ?1",
            [task.to_string()],
        )
        .unwrap();
    window.update(|_, cx| results.update(cx, |results, cx| results.load_page(0, cx)));
    window
        .real_condition(
            &results,
            "retained result page read failure",
            |results, _| results.task.is_none(),
        )
        .await;
    window.run_until_parked();
    assert!(window.debug_bounds("project-home-accept").is_some());
    let retry = window
        .debug_bounds("retry-completed-results")
        .expect("failed retained page offers read-only Retry");
    connection
        .execute(
            "UPDATE tasks SET accepted_at = NULL WHERE id = ?1",
            [task.to_string()],
        )
        .unwrap();
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    window
        .real_condition(&results, "retained result page retry", |results, _| {
            results.task.is_none()
                && matches!(&results.items, CompletedResultsPage::Ready(page) if page.items.iter().any(|item| item.task == task))
        })
        .await;
    drop(connection);

    let button = window
        .debug_bounds("project-home-accept")
        .expect("completed result renders its Accept button");
    window.simulate_click(button.center(), gpui::Modifiers::default());
    let shell = window.update(|_, cx| harness.read(cx).shell.clone());
    let results = window.update(|_, cx| shell.read(cx).completed_results.clone().unwrap());
    window
        .condition(&results, |results, _| match &results.items {
            CompletedResultsPage::Ready(items) => items
                .items
                .iter()
                .any(|item| item.task == task && item.accepted_at.is_some()),
            _ => false,
        })
        .await;
    assert_eq!(
        window.update(|window, cx| {
            let results = results.read(cx);
            (results.focus.is_focused(window), results.notice.clone())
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
                && snapshot.visible()
        }));
        assert!(snapshots.iter().any(|snapshot| {
            snapshot.role() == Some(gpui::Role::Label)
                && snapshot.label() == Some("Accepted: Ship the result")
        }));
        assert!(!snapshots.iter().any(|snapshot| {
            snapshot.role() == Some(gpui::Role::Button)
                && snapshot.label() == Some("Accept completed result: Ship the result")
        }));
    });
    assert!(
        executor
            .block_on(runtime.work_snapshot(project, task, 16))
            .unwrap()
            .accepted_at
            .is_some()
    );

    window.simulate_resize(original_size);
    let mut rejected_result = result.items[0].clone();
    let retry_task = hull_core::TaskId::new();
    rejected_result.task = retry_task;
    rejected_result.accepted_at = None;
    window.update(|window, cx| {
        let shell_entity = harness.read(cx).shell.clone();
        shell_entity.update(cx, |shell, cx| {
            shell
                .completed_results
                .as_ref()
                .unwrap()
                .update(cx, |results, cx| {
                    results.items =
                        CompletedResultsPage::Ready(hull_runtime::ProjectCompletedWorkPage {
                            items: vec![rejected_result.clone()],
                            next_offset: None,
                        });
                    results.error = None;
                    cx.notify();
                });
        });
        window.draw(cx).clear(cx);
    });
    let rejected_button = window
        .debug_bounds("project-home-accept")
        .expect("unaccepted result remains actionable");
    window.update(|window, cx| {
        results.update(cx, |results, cx| {
            results.accept(&rejected_result, results.selection, window, cx);
            results.refresh(cx);
            assert!(results.refresh_pending);
        });
    });

    let error = "Couldn't accept this result. Try again.";
    window
        .condition(&results, |results, _| {
            results.accept_error && results.task.is_none() && !results.refresh_pending
        })
        .await;
    window.update(|_, cx| {
        let results = results.read(cx);
        assert_eq!(results.status(&[]), error);
    });
    window.update(|_, cx| {
        results.update(cx, |results, cx| {
            results.items = CompletedResultsPage::Ready(hull_runtime::ProjectCompletedWorkPage {
                items: vec![rejected_result.clone()],
                next_offset: None,
            });
            cx.notify();
        });
    });
    assert!(rejected_button.size.width > gpui::px(0.));
    // Make the previously missing task valid before retrying, so completion is observed
    // through the durable result rather than racing an immediately restored error.
    executor
        .block_on(runtime.create_work(hull_core::CreateWorkInput {
            task: retry_task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Retry result".to_owned(),
            outcome: "A durable retry".to_owned(),
            done_condition: "The retry is accepted".to_owned(),
            owner,
        }))
        .unwrap();
    executor.block_on(complete_fixture_work(
        &runtime,
        Scope::of_project(project),
        retry_task,
        owner,
    ));
    window.update(|window, cx| window.draw(cx).clear(cx));
    let retry_button = window
        .debug_bounds("project-home-accept")
        .expect("failed result keeps its Accept button available");
    window.simulate_click(retry_button.center(), gpui::Modifiers::default());
    window
        .condition(&results, |results, _| {
            !results.accept_error && results.error.is_none() && results.notice.is_some()
        })
        .await;
    assert!(
        executor
            .block_on(runtime.work_snapshot(project, retry_task, 16))
            .unwrap()
            .accepted_at
            .is_some()
    );
    for index in 0..6 {
        let task = hull_core::TaskId::new();
        executor
            .block_on(runtime.create_work(hull_core::CreateWorkInput {
                task,
                scope: Scope::new(project, None, None).unwrap(),
                title: format!("Additional result {index}"),
                outcome: "Done".into(),
                done_condition: "Reviewed".into(),
                owner,
            }))
            .unwrap();
        executor.block_on(complete_fixture_work(
            &runtime,
            Scope::of_project(project),
            task,
            owner,
        ));
        if index == 2 {
            assert_eq!(
                executor
                    .block_on(data.completed_work_page(0))
                    .unwrap()
                    .items
                    .len(),
                5
            );
        }
    }
    let first_page = executor.block_on(data.completed_work_page(0)).unwrap();
    assert_eq!(first_page.items.len(), 5);
    assert_eq!(first_page.next_offset, Some(5));
    let exactly_five = hull_runtime::ProjectCompletedWorkPage {
        next_offset: None,
        ..first_page.clone()
    };
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell
                .completed_results
                .as_ref()
                .unwrap()
                .update(cx, |results, cx| {
                    results.items = CompletedResultsPage::Ready(exactly_five);
                    cx.notify();
                });
        });
        window.draw(cx).clear(cx);
    });
    let previous = window.debug_bounds("completed-results-previous").unwrap();
    let next = window.debug_bounds("completed-results-next").unwrap();
    assert_eq!(previous.size.height, gpui::px(28.));
    assert_eq!(next.size.height, gpui::px(28.));
    window.simulate_click(next.center(), gpui::Modifiers::default());
    assert_eq!(window.update(|_, cx| results.read(cx).offset), 0);
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell
                .completed_results
                .as_ref()
                .unwrap()
                .update(cx, |results, cx| {
                    results.accepting = None;
                    results.items = CompletedResultsPage::Ready(first_page);
                    cx.notify();
                });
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
        let focus = results.read(cx).focus.clone();
        focus.focus(window, cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("shift-tab");
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_keystrokes("enter");
    window.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    window.condition(&results, |results, _| {
        results.offset == 5 && matches!(&results.items, CompletedResultsPage::Ready(items) if items.items.len() == 3)
    }).await;
    assert!(window.update(|window, cx| { results.read(cx).focus.is_focused(window) }));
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
        .items
        .iter()
        .find(|item| item.accepted_at.is_none())
        .cloned()
        .expect("an unaccepted result is displayed on the later page");
    executor
        .block_on(data.accept_completed_work(externally_accepted.task))
        .expect("another actor accepts a result");
    window.update(|_, cx| {
        results.update(cx, |results, cx| results.refresh(cx));
    });
    window
        .condition(&results, |results, _| {
            results.offset == 5
                && matches!(&results.items, CompletedResultsPage::Ready(items)
                    if !items.items.iter().any(|item| item.task == externally_accepted.task && item.accepted_at.is_none()))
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
    window.condition(&results, |results, _| {
        results.offset == 0 && matches!(&results.items, CompletedResultsPage::Ready(items) if items.items.len() == 5 && items.next_offset == Some(5))
    }).await;
    window.update(|_, cx| {
        results.update(cx, |results, cx| {
            results.refresh(cx);
            results.refresh(cx);
            assert!(results.refresh_pending);
            assert!(matches!(results.items, CompletedResultsPage::Ready(_)));
            results.load_page(0, cx);
            assert!(!results.refresh_pending);
            results.refresh(cx);
            assert!(results.refresh_pending);
            assert_eq!(results.loading_offset, Some(0));
            assert!(matches!(results.items, CompletedResultsPage::Ready(_)));
        });
        shell.update(cx, |shell, cx| {
            let selection = shell.project_home.as_ref().unwrap().selection;
            shell.request_project_home_load(cx);
            assert_ne!(shell.project_home.as_ref().unwrap().selection, selection);
        });
        assert!(results.read(cx).task.is_none());
        assert!(!results.read(cx).refresh_pending);
    });
    let refreshed = window.update(|_, cx| shell.read(cx).completed_results.clone().unwrap());
    window.condition(&refreshed, |results, _| {
        matches!(&results.items, CompletedResultsPage::Ready(items) if items.items.len() == 5 && items.next_offset == Some(5))
    }).await;
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .expect("Runtime drains after the acceptance action test");
}

#[gpui::test]
async fn sidebar_opens_seat_by_identity_after_roster_reorders(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    use crate::sidebar::SidebarEvent;
    use crate::view_model::{CaptureState, fixture_snapshot};

    test_cx.update(crate::theme::init_test_app);
    let (harness, window) = test_cx.add_window_view(shell_harness_view);
    wait_for_shell_restore(&harness, window).await;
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
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
    let project = open_test_project(&executor, &runtime, root.path(), "Deferred lead");
    let data = runtime_data(runtime, &executor, project, "Deferred lead");
    test_cx.update(crate::theme::init_test_app);
    let (harness, window) = test_cx.add_window_view(shell_harness_view);
    wait_for_shell_restore(&harness, window).await;
    let shell = window.update(|_, cx| harness.read(cx).shell.clone());
    let (mut started, release) = hold_request(project, RequestKind::Home);
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.runtime_data = Some(data);
            shell.destination = super::super::AppDestination::ProjectHome;
            let mut home = crate::project_home::ProjectHomeModel::new(
                ProjectSelection::new(project, CommandId::new()),
                "Deferred lead",
            );
            home.lead_designation = crate::project_home::ProjectHomeSection::Failed(
                crate::runtime_data::ProjectLoadError::Busy,
            );
            shell.project_home = Some(home);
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
async fn failed_deferred_lead_read_stops_without_an_automatic_retry(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let executor = event_executor();
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
    let project = open_test_project(&executor, &runtime, root.path(), "Failed lead");
    let data = runtime_data(runtime, &executor, project, "Failed lead");
    test_cx.update(crate::theme::init_test_app);
    let (harness, window) = test_cx.add_window_view(shell_harness_view);
    wait_for_shell_restore(&harness, window).await;
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell.runtime_data = Some(data);
            shell.destination = super::super::AppDestination::ProjectHome;
            let mut home = crate::project_home::ProjectHomeModel::new(
                ProjectSelection::new(project, CommandId::new()),
                "Failed lead",
            );
            home.lead_designation = crate::project_home::ProjectHomeSection::Failed(
                crate::runtime_data::ProjectLoadError::Busy,
            );
            shell.project_home = Some(home);
            shell.pending_lead_chat = Some((project, shell.destination));
            shell.pending_lead_command = Some("/review".to_owned());
            shell.finish_pending_lead_chat(project, window, cx);
            assert!(shell.pending_lead_chat.is_none());
            assert!(shell.pending_lead_command.is_none());
            assert!(shell.project_home_task.is_none());
            assert_eq!(shell.destination, super::super::AppDestination::ProjectHome);
        });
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
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
    let project = open_test_project(&executor, &runtime, root.path(), "First");
    let other = open_test_project(&executor, &runtime, root.path(), "Second");
    let data = runtime_data(runtime, &executor, project, "First");
    test_cx.update(crate::theme::init_test_app);
    let (harness, window) = test_cx.add_window_view(shell_harness_view);
    wait_for_shell_restore(&harness, window).await;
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
    use hull_runtime::testing::{ScriptedProvider, text_turn, tool_calls_turn};
    use hull_runtime::{ProviderId, ProviderRegistration, Route, RouteId, ToolRegistration};
    let project = ProjectId::new();
    let project_root = root.path().join(project.as_uuid().to_string());
    std::fs::create_dir(&project_root).unwrap();
    let task = hull_core::TaskId::new();
    let owner = SeatId::new();
    let scope = Scope::of_project(project);
    executor.block_on(async {
        let provider = ScriptedProvider::new(vec![
            tool_calls_turn(&[(
                "finish-race-result",
                "project.complete_work",
                serde_json::json!({"result": "Done"}),
            )]),
            text_turn("Result recorded"),
        ]);
        let provider_id = ProviderId::from("race-result-fixture");
        let runtime = Runtime::open_with_tools(
            root.path(),
            vec![Route::new(
                RouteId::from("completed-result"),
                provider_id.clone(),
                "https://example.invalid",
                "fixture",
                None,
            )],
            vec![ProviderRegistration {
                id: provider_id,
                name: "Race result fixture".into(),
                adapter: std::sync::Arc::new(provider),
            }],
            vec![ToolRegistration::project_complete_work(project)],
            None,
        )
        .await
        .unwrap();
        runtime
            .create_project(project, "Request races".into(), project_root)
            .await
            .unwrap();
        runtime
            .create_seat(project, owner, "Owner".into(), "worker".into())
            .await
            .unwrap();
        runtime
            .create_work(hull_core::CreateWorkInput {
                task,
                scope,
                title: "Race result".into(),
                outcome: "Done".into(),
                done_condition: "Reviewed".into(),
                owner,
            })
            .await
            .unwrap();
        complete_fixture_work(&runtime, scope, task, owner).await;
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    });

    use super::super::startup_tests::{controlled_shell, scratch_launch};
    use crate::test_wait::RealCondition as _;
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = scratch_launch(root.path(), &shell_path);
    test_cx.update(crate::theme::init_test_app);
    let (shell, window) =
        test_cx.add_window_view(move |window, cx| super::super::AppShell::new(window, cx, launch));
    window
        .real_condition(&shell, "normal scratch startup finishes", |shell, _| {
            shell.runtime_host.is_some() && shell.destination_restore_finished
        })
        .await;
    let (mut home_started, home_release) = hold_request(project, RequestKind::Home);
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.switch_project(project, "Request races".into(), false, cx)
        })
    });
    receive_with_window(&mut home_started, window).await;
    let (data, results) = window.update(|_, cx| {
        let shell = shell.read(cx);
        (
            shell.runtime_data.clone().unwrap(),
            shell.completed_results.clone().unwrap(),
        )
    });
    let (mut page_started, page_release) = hold_request(project, RequestKind::Page);
    window.update(|_, cx| results.update(cx, |results, cx| results.load_page(0, cx)));
    receive_with_window(&mut page_started, window).await;
    executor.block_on(data.accept_completed_work(task)).unwrap();
    window.update(|_, cx| {
        results.update(cx, |results, cx| {
            results.refresh(cx);
            results.refresh(cx);
            assert!(results.refresh_pending);
        })
    });
    home_release.send(()).unwrap();
    window
        .condition(&shell, |shell, _| shell.project_home_task.is_none())
        .await;
    assert!(window.update(|_, cx| matches!(results.read(cx).items, CompletedResultsPage::Loading)));
    page_release.send(()).unwrap();
    window
        .condition(&results, |results, _| {
            matches!(&results.items, CompletedResultsPage::Ready(items)
                if items.items.iter().any(|item| item.task == task && item.accepted_at.is_some()))
        })
        .await;

    assert_cancelled_page_requests(window, &shell, project, task).await;
    let host = window.update(|_, cx| {
        shell.update(cx, |shell, _| {
            shell.reset_project_event_consumer();
            shell.runtime_host.as_ref().unwrap().data()
        })
    });
    executor
        .block_on(host.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

async fn assert_cancelled_page_requests(
    window: &mut gpui::VisualTestContext,
    shell: &gpui::Entity<super::super::AppShell>,
    project: ProjectId,
    task: hull_core::TaskId,
) {
    let results = window.update(|_, cx| shell.read(cx).completed_results.clone().unwrap());
    let (mut old_started, old_release) = hold_request(project, RequestKind::Page);
    window.update(|_, cx| results.update(cx, |results, cx| results.load_page(0, cx)));
    receive_with_window(&mut old_started, window).await;
    window.update(|_, cx| results.update(cx, |results, cx| results.load_page(5, cx)));
    window.run_until_parked();
    assert!(
        old_release.send(()).is_err(),
        "superseded page request is cancelled"
    );
    window.condition(&results, |results, _| {
        results.offset == 5 && matches!(&results.items, CompletedResultsPage::Ready(items) if items.items.is_empty())
    }).await;

    let (mut old_started, old_release) = hold_request(project, RequestKind::Page);
    window.update(|_, cx| results.update(cx, |results, cx| results.load_page(0, cx)));
    receive_with_window(&mut old_started, window).await;
    let old_selection =
        window.update(|_, cx| shell.read(cx).project_home.as_ref().unwrap().selection);
    window.update(|_, cx| shell.update(cx, |shell, cx| shell.request_project_home_load(cx)));
    window.run_until_parked();
    assert!(
        old_release.send(()).is_err(),
        "selection change cancels the old page"
    );
    let refreshed = window.update(|_, cx| shell.read(cx).completed_results.clone().unwrap());
    window
        .condition(&refreshed, |results, _| {
            results.selection != old_selection
                && results.offset == 0
                && matches!(&results.items, CompletedResultsPage::Ready(items)
                    if items.items.iter().any(|item| item.task == task && item.accepted_at.is_some()))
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
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
    let project_a = open_test_project(&executor, &runtime, root.path(), "Project A");
    let project_b = open_test_project(&executor, &runtime, root.path(), "Project B");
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
    wait_for_shell_restore(&harness, window).await;
    let shell = window.update(|_, cx| harness.read(cx).shell.clone());
    let (page_started, page_release) = hold_request(project_a, RequestKind::Page);
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.runtime_data = Some(data.clone());
            shell.destination = super::super::AppDestination::ProjectHome;
            let selection = ProjectSelection::new(project_a, CommandId::new());
            shell.project_home = Some(crate::project_home::ProjectHomeModel::new(
                selection,
                "Project A",
            ));
            shell.completed_results = Some(completed_results_fixture(
                data.clone(),
                selection,
                CompletedResultsPage::Ready(hull_runtime::ProjectCompletedWorkPage {
                    items: Vec::new(),
                    next_offset: None,
                }),
                0,
                shell.window_handle,
                cx,
            ));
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
    let results = window.update(|_, cx| shell.read(cx).completed_results.clone().unwrap());
    for index in 0..4 {
        race.executor
            .block_on(
                race.runtime
                    .rename_project(project_a, format!("Project A {index}")),
            )
            .unwrap();
        window.update(|_, cx| results.update(cx, |results, cx| results.refresh(cx)));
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
        let results = results.read(cx);
        results.refresh_pending && matches!(results.items, CompletedResultsPage::Ready(_))
    }));
    page_release.send(()).unwrap();
    receive_with_window(race.observed_a, window).await;
    window
        .condition(&results, |results, _| results.task.is_none())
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
    let results = window.update(|_, cx| shell.read(cx).completed_results.clone().unwrap());
    let (mut old_started, old_release) = hold_request(project_a, RequestKind::Page);
    race.executor
        .block_on(
            race.runtime
                .rename_project(project_a, "Project A again".into()),
        )
        .unwrap();
    window.update(|_, cx| results.update(cx, |results, cx| results.refresh(cx)));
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
    let next = window.update(|_, cx| shell.read(cx).completed_results.clone().unwrap());
    window
        .condition(&next, |results, _| {
            results.selection.project() == project_b
                && matches!(results.items, CompletedResultsPage::Ready(_))
        })
        .await;
    window.run_until_parked();
    assert!(race.observed_a.try_recv().is_err());
    assert!(
        race.observed_b.try_recv().is_err(),
        "A's response must not refresh B"
    );
}
