use crate::shell::{ProjectSelection, completed_results::CompletedResultsPage};
use crate::sidebar::PROJECT_PAGE_SIZE;
use crate::test_wait::RealCondition as _;
use gpui::{AppContext as _, IntoElement, ParentElement, Render, Styled};
use hull_core::{CommandId, ProjectId, Scope, SeatId};
use hull_runtime::{Runtime, ShutdownMode};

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
    crate::runtime_data::test_support::seed_project_list(
        &root,
        (0..PROJECT_PAGE_SIZE).map(|index| (ProjectId::new(), format!("Filler {index:03}"))),
    );
    let runtime = executor.block_on(async {
        let runtime = scripted_host_runtime(root.path(), routed_question_provider()).await;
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

    let sidebar = window.update(|_, cx| harness.read(cx).shell.read(cx).sidebar.clone());
    window
        .real_condition(&sidebar, "first sidebar project page", |sidebar, _| {
            sidebar.next_offset.is_some()
        })
        .await;

    wait_for_inbox_count(
        window,
        &harness,
        "workspace Inbox count after startup",
        crate::decisions::InboxCountState::Ready(110),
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
        crate::decisions::InboxCountState::Ready(105),
        "re-entering Inbox rereads the count without blanking the last one"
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

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises failed and successful Retry on the same mounted project."
)]
async fn unavailable_project_folder_keeps_one_retry_and_restores_work(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::project_home::ProjectHomeSection;
    use crate::runtime_data::ProjectRootRecoveryOutcome;
    const RETRY: &str = "retry-project-root-recovery";

    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let executor = event_executor();
    use crate::runtime_data::test_support::{routed_question_provider, scripted_host_runtime};
    let runtime = executor.block_on(scripted_host_runtime(
        root.path(),
        routed_question_provider(),
    ));
    let project = open_test_project(&executor, &runtime, root.path(), "Folder recovery");
    let seat = hull_core::SeatId::new();
    executor.block_on(async {
        runtime
            .create_seat(project, seat, "Requester".into(), "worker".into())
            .await
            .unwrap();
        runtime
            .create_task(
                project,
                hull_core::TaskId::new(),
                "Choose a route".into(),
                seat,
            )
            .await
            .unwrap();
    });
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
        let title_focus = shell
            .read(cx)
            .project_home_view
            .read(cx)
            .title_focus
            .clone();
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
            assert!(!home.root_recovery_checking && home.root_recovery_result.is_none());
            home.selection = selection;
        });
    });
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    window
        .condition(&shell, |shell, _| {
            shell.project_home.as_ref().is_some_and(|home| {
                home.root_recovery_result == Some(ProjectRootRecoveryOutcome::StillUnavailable)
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
        assert!(
            shell
                .read(cx)
                .project_home_view
                .read(cx)
                .title_focus
                .is_focused(window)
        );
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
    use hull_runtime::testing::{ScriptedProvider, tool_calls_turn};
    use hull_runtime::{ProviderId, ProviderRegistration, Route, RouteId, ToolRegistration};
    let project = ProjectId::new();
    let route = RouteId::from("completed-result");
    let provider_id = ProviderId::from("completed-result-fixture");
    let provider = ScriptedProvider::new(Vec::new()).with_responder(|turn, _| {
        let result = match turn {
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
            input: vec![hull_core::Message::new(
                hull_core::MessageId::new(),
                hull_core::Role::User,
                vec![hull_core::ContentBlock::Text {
                    text: "Do the requested work.".into(),
                }],
            )],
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
        (true, None)
    );
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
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
            input: vec![hull_core::Message::new(
                hull_core::MessageId::new(),
                hull_core::Role::User,
                vec![hull_core::ContentBlock::Text {
                    text: "Do the requested work.".into(),
                }],
            )],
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
            !results.accept_error
                && results.error.is_none()
                && results.accepting.is_none()
                && results.task.is_none()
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
                input: vec![hull_core::Message::new(
                    hull_core::MessageId::new(),
                    hull_core::Role::User,
                    vec![hull_core::ContentBlock::Text {
                        text: "Do the requested work.".into(),
                    }],
                )],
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
                    .block_on(data.completed_work_page(0, Default::default()))
                    .unwrap()
                    .items
                    .len(),
                5
            );
        }
    }
    let first_page = executor
        .block_on(data.completed_work_page(0, Default::default()))
        .unwrap();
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
    assert!(
        window.debug_bounds("completed-results-previous").is_none()
            && window.debug_bounds("completed-results-next").is_none(),
        "a single page has no paging controls"
    );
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
    let previous = window.debug_bounds("completed-results-previous").unwrap();
    let next = window.debug_bounds("completed-results-next").unwrap();
    assert_eq!(previous.size.height, gpui::px(28.));
    assert_eq!(next.size.height, gpui::px(28.));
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
    let later_page = executor
        .block_on(data.completed_work_page(5, Default::default()))
        .unwrap();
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
    use crate::voice_preferences::VoicePreferences;
    window.update(|window, cx| {
        cx.set_global(VoicePreferences::load(Some(root.path())));
        window.draw(cx).clear(cx);
    });
    for (button, expected) in [("Clear all", 0), ("Undo", 5)] {
        let bounds = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|s| s.label() == Some(button))
                .unwrap()
                .bounds()
        });
        window.simulate_click(bounds.center(), gpui::Modifiers::default());
        window.real_condition(&refreshed, "clear and restore across pages", |results,_|{
            results.task.is_none() && matches!(&results.items, CompletedResultsPage::Ready(items) if items.items.len()==expected)
        }).await;
        let prefs = VoicePreferences::load(Some(root.path()));
        assert_eq!(prefs.cleared_results.contains_key(&project), expected == 0);
    }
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
#[expect(
    clippy::too_many_lines,
    reason = "One tiled-team journey: per-seat drafts, an offscreen recipient and lazy columns."
)]
async fn tiled_team_keeps_the_selected_recipient_offscreen_and_each_seat_draft(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::view_model::SeatRoster;
    use gpui::{Modifiers, ScrollDelta, ScrollEvent, point, px};
    use hull_runtime::testing::{ScriptedProvider, text_turn};
    use hull_runtime::{ProviderId, ProviderRegistration, Route, RouteId};

    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let executor = event_executor();
    // A configured, signed-in route, so the shared composer can send.
    std::fs::write(
        root.path().join("provider-routes.json"),
        serde_json::json!({
            "default_route": "team-route",
            "routes": [{
                "id": "team-route", "provider_id": "team-provider", "provider": "anthropic",
                "endpoint": "https://api.anthropic.com", "api_key_env": "PATH",
                "model": "claude-haiku-5-5"
            }]
        })
        .to_string(),
    )
    .unwrap();
    let release = std::sync::Arc::new(tokio::sync::Notify::new());
    let provider = ScriptedProvider::new(Vec::new())
        .with_responder(|turn, _| match turn {
            1 => text_turn("Held turn finished"),
            _ => text_turn(&"A line of project history.\n\n".repeat(60)),
        })
        .with_gate_at_call(1, std::sync::Arc::default(), release.clone());
    let runtime = executor
        .block_on(Runtime::open_with_providers(
            root.path(),
            vec![Route::new(
                RouteId::from("team-route"),
                ProviderId::from("team-provider"),
                "https://api.anthropic.com",
                "claude-haiku-5-5",
                Some(hull_runtime::CredentialRef::from("team-credential")),
            )],
            vec![ProviderRegistration {
                id: ProviderId::from("team-provider"),
                name: "Anthropic".into(),
                adapter: std::sync::Arc::new(provider),
            }],
        ))
        .unwrap();
    runtime
        .set_initial_host_provider_route_settings(hull_runtime::HostProviderRouteSettings {
            default_route: Some(RouteId::from("team-route")),
            configured_routes: vec![RouteId::from("team-route")],
            route_summaries: vec![hull_runtime::ConfiguredRouteSummary {
                id: RouteId::from("team-route"),
                enabled: true,
                provider_id: "team-provider".into(),
                credential_route: None,
                model: "claude-haiku-5-5".into(),
                provider_name: "Anthropic",
                oauth_provider: None,
                supports_effort: true,
                allows_keyless: false,
                has_credential_metadata: true,
            }],
            ..Default::default()
        })
        .unwrap();
    let project = open_test_project(&executor, &runtime, root.path(), "Team");
    let lead = SeatId::new();
    let seats: Vec<SeatId> = (0..10).map(|_| SeatId::new()).collect();
    for (index, seat) in std::iter::once(lead)
        .chain(seats.iter().copied())
        .enumerate()
    {
        executor
            .block_on(runtime.create_seat(project, seat, format!("Seat {index}"), "worker".into()))
            .expect("seat is created");
    }
    let snapshot = executor
        .block_on(runtime.seat_view_snapshot(project, 100))
        .expect("roster loads");
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Team",
        root.path().to_owned(),
    );
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::default());
    });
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
    window.simulate_resize(gpui::size(px(1280.), px(800.)));
    let shell = window.update(|_, cx| harness.read(cx).shell.clone());
    let (first, second, last) = (seats[0], seats[1], seats[9]);
    // Debug selectors are static; a test leaks its few tile names.
    let tile = |seat: SeatId| -> &'static str { format!("team-tile-{seat}").leak() };
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.runtime_data = Some(data.clone());
            let mut home = crate::project_home::ProjectHomeModel::new(
                ProjectSelection::new(project, CommandId::new()),
                "Team",
            );
            home.lead_designation =
                crate::project_home::ProjectHomeSection::Ready(hull_core::ProjectLeadDesignation {
                    state: hull_core::ProjectLeadState::Designated,
                    seat: Some(lead),
                });
            shell.project_home = Some(home);
            shell.set_roster(SeatRoster::from_runtime("Team".into(), snapshot), cx);
            shell.open_seat(first, None, window, cx);
        });
    });
    let recipient = |window: &mut gpui::VisualTestContext| {
        window.update(|_, cx| {
            let shell = shell.read(cx);
            shell
                .active_seat_view(cx)
                .map(|view| (view.read(cx).target().seat, view.clone()))
        })
    };
    let draw = |window: &mut gpui::VisualTestContext| {
        // Panel motion runs on the test clock.
        window
            .executor()
            .advance_clock(std::time::Duration::from_millis(1000));
        window.run_until_parked();
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
    };
    let label_center = |window: &mut gpui::VisualTestContext, label: &str| {
        window.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .find(|item| item.label() == Some(label) && item.visible())
                .map(|item| item.bounds().center())
        })
    };
    let composer_value = |window: &mut gpui::VisualTestContext, value: &str| {
        window.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.value() == Some(value))
        })
    };
    draw(window);
    let (_, chat) = recipient(window).expect("the first seat opens");
    window.update(|window, cx| chat.update(cx, |chat, cx| chat.focus_composer(window, cx)));
    window.simulate_input("Draft for the first seat");
    assert!(label_center(window, "Show team chats").is_some());
    window.simulate_keystrokes("cmd-shift-t");
    draw(window);
    draw(window);
    assert!(
        window.debug_bounds("team-tiles").is_some(),
        "the team chats tile"
    );
    assert!(label_center(window, "Show one chat").is_some());
    assert!(
        window.debug_bounds(tile(last)).is_none(),
        "a column far offscreen loads no chat"
    );

    let second_tile = window
        .debug_bounds(tile(second))
        .expect("the second seat's tile is in view");
    window.simulate_click(second_tile.center(), Modifiers::default());
    draw(window);
    let (selected, chat) = recipient(window).unwrap();
    assert_eq!(selected, second, "clicking a tile selects its seat");
    assert!(window.debug_bounds("seat-replying-to").is_some());
    window.update(|window, cx| chat.update(cx, |chat, cx| chat.focus_composer(window, cx)));
    window.simulate_input("Message for the second seat");

    let grid = window.debug_bounds("team-tiles").unwrap();
    window.simulate_event(ScrollEvent {
        position: point(grid.left() + px(40.), grid.top() + px(200.)),
        delta: ScrollDelta::Pixels(point(px(-3000.), px(0.))),
        ..Default::default()
    });
    draw(window);
    draw(window);
    assert!(
        window
            .debug_bounds(tile(second))
            .is_none_or(|tile| tile.right() <= grid.left()),
        "the selected tile scrolled offscreen"
    );
    assert!(
        window.debug_bounds(tile(last)).is_some(),
        "the last column loads once it scrolls into view"
    );
    assert_eq!(
        recipient(window).unwrap().0,
        second,
        "scrolling keeps the recipient"
    );
    window.simulate_keystrokes("enter");
    let delivered = |runtime: &Runtime| {
        executor
            .block_on(runtime.seat_transcript_runs(Some(project), second))
            .unwrap()
            .iter()
            .any(|run| run.state == Some(hull_core::RunState::Completed))
    };
    window
        .real_condition(
            &chat,
            "Send reaches the selected seat while offscreen",
            |_, _| delivered(&runtime),
        )
        .await;
    assert!(
        executor
            .block_on(runtime.seat_transcript_runs(Some(project), first))
            .unwrap()
            .is_empty(),
        "the first seat received nothing"
    );

    window.simulate_event(ScrollEvent {
        position: point(grid.left() + px(40.), grid.top() + px(200.)),
        delta: ScrollDelta::Pixels(point(px(3000.), px(0.))),
        ..Default::default()
    });
    draw(window);
    draw(window);
    let first_tile = window
        .debug_bounds(tile(first))
        .expect("scrolling back shows the first seat");
    let second_tile = window.debug_bounds(tile(second)).unwrap();
    let reading = |window: &mut gpui::VisualTestContext| {
        window.update(|_, cx| {
            shell
                .read(cx)
                .team_tiles
                .as_ref()
                .unwrap()
                .read(cx)
                .transcript(second)
                .is_some_and(|transcript| transcript.read(cx).is_reading_history())
        })
    };
    for _ in 0..8 {
        draw(window);
        window.simulate_event(ScrollEvent {
            position: second_tile.center(),
            delta: ScrollDelta::Lines(point(0., 8.)),
            ..Default::default()
        });
        if reading(window) {
            break;
        }
    }
    assert!(
        reading(window),
        "scrolling the second tile pauses following, {second_tile:?} in {grid:?}"
    );
    window.simulate_click(first_tile.center(), Modifiers::default());
    draw(window);
    assert_eq!(recipient(window).unwrap().0, first);
    assert!(
        composer_value(window, "Draft for the first seat"),
        "selecting a seat restores its draft"
    );
    assert!(
        reading(window),
        "reading history survives selecting another seat"
    );
    window.simulate_click(second_tile.center(), Modifiers::default());
    draw(window);
    assert!(reading(window), "returning keeps the reader off the tail");

    // What waits for a busy seat shows in its own tile while another tile is selected.
    let (_, chat) = recipient(window).unwrap();
    let queue: &'static str = format!("team-tile-queue-{second}").leak();
    // As with `hull seat send`, each sender keeps its run's stream, so no tile can follow it.
    let mut senders = Vec::new();
    for text in ["Hold the turn", "First waiting", "Second waiting"] {
        let seat = executor
            .block_on(runtime.seat_view_snapshot(project, 100))
            .unwrap()
            .seats
            .into_iter()
            .find(|seat| seat.seat == second)
            .unwrap();
        let target = crate::seat_view::SeatViewTarget {
            project: Some(project),
            seat: second,
        };
        let sender = executor
            .block_on(data.host_data().send_seat_message(
                target,
                Some((data.clone(), seat)),
                text.into(),
                hull_core::RunId::new(),
                Vec::new(),
            ))
            .unwrap();
        senders.push(sender);
    }
    let waiting = || {
        runtime
            .queued_seat_messages(Some(project), second)
            .unwrap()
            .len()
    };
    assert_eq!(waiting(), 2);
    window.simulate_click(first_tile.center(), Modifiers::default());
    draw(window);
    assert_eq!(recipient(window).unwrap().0, first);
    let entries = window.debug_bounds(queue).expect("the messages show");
    assert!(second_tile.contains(&entries.center()), "in their own tile");
    release.notify_one();
    window
        .real_condition(&chat, "the seat reads both messages", |_, _| waiting() == 0)
        .await;
    draw(window);
    assert!(
        window.debug_bounds(queue).is_none(),
        "nothing stale remains"
    );
    let transcript = window.update(|_, cx| {
        let tiles = shell.read(cx).team_tiles.as_ref().unwrap().read(cx);
        tiles.transcript(second).unwrap()
    });
    window
        .real_condition(&transcript, "the tile shows the held reply", |view, _| {
            crate::transcript::tests::settled_copy_target(view, "Held turn finished").is_some()
        })
        .await;
    window.simulate_click(second_tile.center(), Modifiers::default());
    draw(window);
    window.simulate_click(first_tile.center(), Modifiers::default());
    draw(window);
    assert!(window.debug_bounds(queue).is_none());
    // The newly opened seat's header settles a frame later.
    draw(window);
    let toggle = label_center(window, "Show one chat").unwrap();
    window.simulate_click(toggle, Modifiers::default());
    // The grid leaves over the panel motion, then the single chat takes its place.
    for _ in 0..8 {
        window
            .executor()
            .advance_clock(std::time::Duration::from_millis(100));
        draw(window);
    }
    assert!(window.debug_bounds("team-tiles").is_none());
    assert_eq!(
        recipient(window).unwrap().0,
        first,
        "one chat opens the selected seat"
    );
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .expect("Runtime drains after the tiled team test");
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "One follow-up journey: draft, Follow up, focused composer, send with context."
)]
async fn follow_up_opens_the_delivering_seat_with_the_result_as_context(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::view_model::SeatRoster;
    use hull_runtime::testing::{ScriptedProvider, text_turn, tool_calls_turn};
    use hull_runtime::{ProviderId, ProviderRegistration, Route, RouteId, ToolRegistration};

    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let executor = event_executor();
    // A configured, signed-in route, so the composer can send.
    std::fs::write(
        root.path().join("provider-routes.json"),
        serde_json::json!({
            "default_route": "team-route",
            "routes": [{
                "id": "team-route", "provider_id": "team-provider", "provider": "anthropic",
                "endpoint": "https://api.anthropic.com", "api_key_env": "PATH",
                "model": "claude-haiku-5-5"
            }]
        })
        .to_string(),
    )
    .unwrap();
    let project = ProjectId::new();
    let provider = std::sync::Arc::new(ScriptedProvider::new(Vec::new()).with_responder(
        |turn, _| match turn {
            0 => tool_calls_turn(&[(
                "complete-0",
                "project.complete_work",
                serde_json::json!({"result": "Release check passed: 42 tests green."}),
            )]),
            1 => text_turn("Result recorded"),
            _ => text_turn("The smoke test caught it."),
        },
    ));
    let runtime = executor
        .block_on(Runtime::open_with_tools(
            root.path(),
            vec![Route::new(
                RouteId::from("team-route"),
                ProviderId::from("team-provider"),
                "https://api.anthropic.com",
                "claude-haiku-5-5",
                Some(hull_runtime::CredentialRef::from("team-credential")),
            )],
            vec![ProviderRegistration {
                id: ProviderId::from("team-provider"),
                name: "Anthropic".into(),
                adapter: provider.clone(),
            }],
            vec![ToolRegistration::project_complete_work(project)],
            None,
        ))
        .unwrap();
    runtime
        .set_initial_host_provider_route_settings(hull_runtime::HostProviderRouteSettings {
            default_route: Some(RouteId::from("team-route")),
            configured_routes: vec![RouteId::from("team-route")],
            route_summaries: vec![hull_runtime::ConfiguredRouteSummary {
                id: RouteId::from("team-route"),
                enabled: true,
                provider_id: "team-provider".into(),
                credential_route: None,
                model: "claude-haiku-5-5".into(),
                provider_name: "Anthropic",
                oauth_provider: None,
                supports_effort: true,
                allows_keyless: false,
                has_credential_metadata: true,
            }],
            ..Default::default()
        })
        .unwrap();
    let project_root = root.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    executor
        .block_on(runtime.create_project(project, "Release".into(), project_root))
        .unwrap();
    let (lead, reviewer) = (SeatId::new(), SeatId::new());
    for (seat, name) in [(lead, "Lead"), (reviewer, "Reviewer")] {
        executor
            .block_on(runtime.create_seat(project, seat, name.into(), "worker".into()))
            .expect("seat is created");
    }
    let task = hull_core::TaskId::new();
    executor
        .block_on(runtime.create_work(hull_core::CreateWorkInput {
            task,
            scope: Scope::of_project(project),
            title: "Release check".to_owned(),
            outcome: "A checked release".to_owned(),
            done_condition: "The checks pass".to_owned(),
            owner: reviewer,
            input: vec![hull_core::Message::new(
                hull_core::MessageId::new(),
                hull_core::Role::User,
                vec![hull_core::ContentBlock::Text {
                    text: "Run the release check.".into(),
                }],
            )],
        }))
        .expect("work is created");
    executor
        .block_on(runtime.generate(
            reviewer,
            hull_runtime::SeatMessageExecution {
                run: hull_core::RunId::new(),
                work: Some((Scope::of_project(project), task)),
                route: RouteId::from("team-route"),
                max_output_tokens: None,
            },
            vec![hull_core::Message::new(
                hull_core::MessageId::new(),
                hull_core::Role::User,
                vec![hull_core::ContentBlock::Text {
                    text: "Run the release check.".into(),
                }],
            )],
            None,
        ))
        .expect("the reviewer delivers its result");
    let page = executor
        .block_on(runtime.project_completed_work_page(project, 0))
        .expect("completed result loads");
    let snapshot = executor
        .block_on(runtime.seat_view_snapshot(project, 100))
        .expect("roster loads");
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Release",
        root.path().to_owned(),
    );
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
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(900.)));
    let shell = window.update(|_, cx| harness.read(cx).shell.clone());
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.runtime_data = Some(data.clone());
            let mut home = crate::project_home::ProjectHomeModel::new(
                ProjectSelection::new(project, CommandId::new()),
                "Release",
            );
            home.lead_designation =
                crate::project_home::ProjectHomeSection::Ready(hull_core::ProjectLeadDesignation {
                    state: hull_core::ProjectLeadState::Designated,
                    seat: Some(lead),
                });
            let selection = home.selection;
            shell.project_home = Some(home);
            shell.set_roster(SeatRoster::from_runtime("Release".into(), snapshot), cx);
            // A draft started earlier in the reviewer's chat.
            shell.open_seat(reviewer, None, window, cx);
            let results = completed_results_fixture(
                data.clone(),
                selection,
                CompletedResultsPage::Ready(page.clone()),
                0,
                shell.window_handle,
                cx,
            );
            shell.set_completed_results(results, cx);
        });
    });
    window.run_until_parked();
    let chat = window.update(|_, cx| shell.read(cx).active_seat_view(cx).cloned().unwrap());
    window.update(|window, cx| chat.update(cx, |chat, cx| chat.focus_composer(window, cx)));
    window.simulate_input("Which test");
    window.update(|_, cx| shell.update(cx, |shell, cx| shell.show_project_home(cx)));
    window.run_until_parked();

    let item = page.items.iter().find(|item| item.task == task).unwrap();
    assert_eq!(item.delivered_by, Some(reviewer));
    window.update(|window, cx| window.draw(cx).clear(cx));
    let follow_up = window
        .debug_bounds("project-home-follow-up")
        .expect("the delivered result offers Follow up");
    window.simulate_click(follow_up.center(), gpui::Modifiers::default());
    window.run_until_parked();

    let chat = window.update(|_, cx| shell.read(cx).active_seat_view(cx).cloned());
    let chat = chat.expect("Follow up opens a seat chat");
    let context = "Follow-up context: Result: Release check";
    window.update(|window, cx| {
        assert_eq!(
            chat.read(cx).target().seat,
            reviewer,
            "the delivering seat opens"
        );
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots
                .iter()
                .any(|item| item.value() == Some("Which test") && item.focused() == Some(true)),
            "the draft stays and the composer is ready to type"
        );
        assert!(
            snapshots
                .iter()
                .any(|item| item.label() == Some(context) && item.visible()),
            "the result rides along as context"
        );
    });

    window.simulate_input(" caught that?");
    window.simulate_keystrokes("enter");
    let instruction_sent = || {
        provider.requests(|requests| {
            requests.iter().any(|request| {
                request.messages.iter().any(|message| {
                    let text = message
                        .content()
                        .iter()
                        .filter_map(|block| match block {
                            hull_core::ContentBlock::Text { text } => Some(text.as_str()),
                            _ => None,
                        })
                        .collect::<String>();
                    text.contains("Release check passed: 42 tests green.")
                        && text.contains("Which test caught that?")
                        && text.contains(&task.to_string())
                })
            })
        })
    };
    window
        .real_condition(&chat, "the follow-up reaches the reviewer", |_, _| {
            instruction_sent()
        })
        .await;
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some(context)),
            "a sent follow-up is spent"
        );
    });
    let after = executor
        .block_on(runtime.project_completed_work_page(project, 0))
        .unwrap();
    assert_eq!(
        after
            .items
            .iter()
            .find(|item| item.task == task)
            .map(|item| item.accepted_at),
        Some(None),
        "following up leaves the result unaccepted"
    );
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .expect("Runtime drains after the follow-up test");
}

/// A lead and three more seats tiled in a window whose chat area (right of the sidebar) is
/// `grid_width` wide: the lead fills column one, two seats share column two, one is in column three.
struct FourSeatTiles<'a> {
    window: &'a mut gpui::VisualTestContext,
    shell: gpui::Entity<super::super::AppShell>,
    executor: tokio::runtime::Runtime,
    runtime: Runtime,
    /// The lead, then the other seats in roster order.
    seats: [SeatId; 4],
    _root: tempfile::TempDir,
}

impl FourSeatTiles<'_> {
    fn draw(&mut self) {
        // Panel motion runs on the test clock.
        self.window
            .executor()
            .advance_clock(std::time::Duration::from_millis(1000));
        self.window.run_until_parked();
        self.window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
    }

    fn tile(&mut self, index: usize) -> Option<gpui::Bounds<gpui::Pixels>> {
        // Debug selectors are static; a test leaks its few tile names.
        let selector: &'static str = format!("team-tile-{}", self.seats[index]).leak();
        self.window.debug_bounds(selector)
    }

    fn grid(&mut self) -> gpui::Bounds<gpui::Pixels> {
        self.window
            .debug_bounds("team-tiles")
            .expect("the grid shows")
    }

    fn scroll(&mut self, delta: f32) {
        let grid = self.grid();
        self.window.simulate_event(gpui::ScrollEvent {
            position: gpui::point(grid.left() + gpui::px(40.), grid.top() + gpui::px(200.)),
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(delta), gpui::px(0.))),
            ..Default::default()
        });
        self.draw();
        self.draw();
    }

    fn vertical_scroll(&mut self, delta: f32, command: bool) {
        let position = self.tile(1).unwrap().center();
        self.window.simulate_event(gpui::ScrollEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(delta))),
            modifiers: gpui::Modifiers {
                platform: command,
                ..Default::default()
            },
            ..Default::default()
        });
        // The columns ease to their new width over a few dozen frames.
        for _ in 0..40 {
            self.draw();
        }
    }

    fn recipient(&mut self) -> SeatId {
        self.window.update(|_, cx| {
            self.shell
                .read(cx)
                .active_seat_view(cx)
                .map(|view| view.read(cx).target().seat)
                .expect("a seat is open")
        })
    }
}

async fn open_four_seat_tiles(
    test_cx: &mut gpui::TestAppContext,
    grid_width: f32,
    open_seat: usize,
) -> FourSeatTiles<'_> {
    use crate::view_model::SeatRoster;
    use gpui::{px, size};

    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let executor = event_executor();
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
    let project = open_test_project(&executor, &runtime, root.path(), "Team");
    let mut seats = [SeatId::new(), SeatId::new(), SeatId::new(), SeatId::new()];
    for (index, seat) in seats.iter().enumerate() {
        executor
            .block_on(runtime.create_seat(project, *seat, format!("Seat {index}"), "worker".into()))
            .expect("seat is created");
    }
    let snapshot = executor
        .block_on(runtime.seat_view_snapshot(project, 100))
        .expect("roster loads");
    // The lead first, then the other seats as the roster lists them.
    let lead = seats[0];
    let others = snapshot
        .seats
        .iter()
        .map(|seat| seat.seat)
        .filter(|seat| *seat != lead);
    for (slot, seat) in seats[1..].iter_mut().zip(others) {
        *slot = seat;
    }
    let data = runtime_data(runtime.clone(), &executor, project, "Team");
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
    let shell = window.update(|_, cx| harness.read(cx).shell.clone());
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.runtime_data = Some(data);
            let mut home = crate::project_home::ProjectHomeModel::new(
                ProjectSelection::new(project, CommandId::new()),
                "Team",
            );
            home.lead_designation =
                crate::project_home::ProjectHomeSection::Ready(hull_core::ProjectLeadDesignation {
                    state: hull_core::ProjectLeadState::Designated,
                    seat: Some(lead),
                });
            shell.project_home = Some(home);
            shell.set_roster(SeatRoster::from_runtime("Team".into(), snapshot), cx);
            shell.open_seat(seats[0], None, window, cx);
            shell.toggle_team_chats(window, cx);
        });
    });
    let mut tiles = FourSeatTiles {
        window,
        shell,
        executor,
        runtime,
        seats,
        _root: root,
    };
    // The sidebar takes the rest of the window.
    tiles.window.simulate_resize(size(px(2000.), px(800.)));
    tiles.draw();
    tiles.draw();
    let sidebar = 2000. - f32::from(tiles.grid().size.width);
    tiles
        .window
        .simulate_resize(size(px(sidebar + grid_width), px(800.)));
    tiles.draw();
    tiles.draw();
    if open_seat != 0 {
        // Open from another seat once the chat area has its final width, as a user would.
        let (shell, seat) = (tiles.shell.clone(), tiles.seats[open_seat]);
        tiles.window.update(|window, cx| {
            shell.update(cx, |shell, cx| shell.open_seat(seat, None, window, cx));
        });
        tiles.draw();
        tiles.draw();
    }
    tiles
}

impl FourSeatTiles<'_> {
    fn finish(self) {
        self.executor
            .block_on(self.runtime.shutdown(ShutdownMode::Drain))
            .expect("Runtime drains after the tiled layout test");
    }
}

#[gpui::test]
async fn four_tiled_seats_share_a_wide_chat_area_equally(test_cx: &mut gpui::TestAppContext) {
    let mut tiles = open_four_seat_tiles(test_cx, 1200., 0).await;
    let grid = tiles.grid();
    assert_eq!(
        f32::from(grid.size.width),
        1200.,
        "the chat area is 1,200 px"
    );
    let (lead, first, second, third) = (
        tiles.tile(0).unwrap(),
        tiles.tile(1).unwrap(),
        tiles.tile(2).unwrap(),
        tiles.tile(3).unwrap(),
    );
    for column in [lead, first, third] {
        assert_eq!(f32::from(column.size.width), 400., "three 400 px columns");
    }
    assert_eq!(lead.left(), grid.left(), "the lead opens column one");
    assert_eq!(
        first.left(),
        lead.right(),
        "column two follows edge to edge"
    );
    assert_eq!(second.left(), first.left(), "two seats share column two");
    assert!(
        (f32::from(second.top()) - f32::from(first.bottom())).abs() <= 1.,
        "stacked tiles meet at the divider"
    );
    assert_eq!(
        third.left(),
        first.right(),
        "the last seat opens column three"
    );
    assert_eq!(third.right(), grid.right(), "the columns fill the area");
    assert_eq!(
        lead.size.height, grid.size.height,
        "the lead fills its column"
    );
    tiles.finish();
}

#[gpui::test]
async fn command_scroll_over_a_tile_widens_every_column_and_plain_scroll_does_not(
    test_cx: &mut gpui::TestAppContext,
) {
    let mut tiles = open_four_seat_tiles(test_cx, 1200., 0).await;
    tiles.vertical_scroll(60., false);
    assert_eq!(f32::from(tiles.tile(0).unwrap().size.width), 400.);
    tiles.vertical_scroll(60., true);
    for seat in 0..2 {
        assert_eq!(
            f32::from(tiles.tile(seat).unwrap().size.width),
            600.,
            "scrolling up with ⌘ widens every column to fit two across"
        );
    }
    tiles.finish();
}

#[gpui::test]
async fn command_scroll_at_a_partial_column_limit_does_not_reverse_direction(
    test_cx: &mut gpui::TestAppContext,
) {
    let mut tiles = open_four_seat_tiles(test_cx, 1032., 0).await;
    assert_eq!(f32::from(tiles.tile(0).unwrap().size.width), 360.);

    tiles.vertical_scroll(-60., true);
    assert_eq!(
        f32::from(tiles.tile(0).unwrap().size.width),
        360.,
        "narrowing at the minimum width must not widen the grid"
    );
    tiles.vertical_scroll(60., true);
    assert_eq!(f32::from(tiles.tile(0).unwrap().size.width), 516.);
    tiles.vertical_scroll(-60., true);
    assert_eq!(
        f32::from(tiles.tile(0).unwrap().size.width),
        360.,
        "the round trip returns to the constrained starting width"
    );
    tiles.finish();
}

#[gpui::test]
async fn widen_does_not_shrink_manual_columns_after_the_window_shrinks(
    test_cx: &mut gpui::TestAppContext,
) {
    let mut tiles = open_four_seat_tiles(test_cx, 1440., 0).await;
    tiles.vertical_scroll(60., true);
    assert_eq!(f32::from(tiles.tile(0).unwrap().size.width), 720.);

    tiles
        .window
        .simulate_resize(gpui::size(gpui::px(1100.), gpui::px(800.)));
    tiles.draw();
    tiles.draw();
    assert!(f32::from(tiles.grid().size.width) < 1080.);
    tiles.vertical_scroll(60., true);
    assert!(
        f32::from(tiles.tile(0).unwrap().size.width) >= 720.,
        "Widen must not shrink a manually widened column after a viewport reduction"
    );
    tiles.finish();
}

#[gpui::test]
async fn four_tiled_seats_scroll_sideways_in_a_narrow_chat_area(
    test_cx: &mut gpui::TestAppContext,
) {
    let mut tiles = open_four_seat_tiles(test_cx, 900., 0).await;
    let grid = tiles.grid();
    assert_eq!(f32::from(grid.size.width), 900., "the chat area is 900 px");
    let (lead, first, third) = (
        tiles.tile(0).unwrap(),
        tiles.tile(1).unwrap(),
        tiles.tile(3).unwrap(),
    );
    assert_eq!(f32::from(lead.size.width), 360., "columns stop at 360 px");
    assert_eq!(
        lead.left(),
        grid.left(),
        "opened from the lead, the grid sits at its left edge"
    );
    assert_eq!(first.right(), grid.left() + gpui::px(720.));
    assert_eq!(
        third.left(),
        grid.left() + gpui::px(720.),
        "the first two columns and half of the third show"
    );
    assert_eq!(third.right() - grid.right(), gpui::px(180.));

    tiles.scroll(-3000.);
    let third = tiles.tile(3).unwrap();
    assert_eq!(
        third.right(),
        grid.right(),
        "scrolling reaches the last column"
    );
    assert_eq!(
        tiles.tile(0).unwrap().left(),
        grid.left() - gpui::px(180.),
        "the lead scrolls with the other columns"
    );
    tiles.finish();
}

#[gpui::test]
async fn opening_from_another_seat_keeps_that_seat_visible(test_cx: &mut gpui::TestAppContext) {
    let mut tiles = open_four_seat_tiles(test_cx, 900., 3).await;
    let grid = tiles.grid();
    let third = tiles.tile(3).unwrap();
    assert!(
        third.left() >= grid.left() && third.right() <= grid.right(),
        "the selected seat's column is fully in view"
    );
    tiles.finish();
}

#[gpui::test]
async fn clicking_a_partly_visible_tile_selects_it_without_moving_the_grid(
    test_cx: &mut gpui::TestAppContext,
) {
    let mut tiles = open_four_seat_tiles(test_cx, 900., 0).await;
    let before = tiles.tile(3).unwrap();
    let lead_before = tiles.tile(0).unwrap();
    assert!(
        before.right() > tiles.grid().right(),
        "the tile is partly visible"
    );
    let visible = gpui::point(before.left() + gpui::px(40.), before.top() + gpui::px(120.));
    tiles
        .window
        .simulate_click(visible, gpui::Modifiers::default());
    tiles.draw();
    tiles.draw();
    assert_eq!(
        tiles.recipient(),
        tiles.seats[3],
        "the click selects the seat"
    );
    // Only the horizontal place is the grid's; the header above can differ per seat.
    let after = tiles.tile(3).unwrap();
    assert_eq!(
        (after.left(), after.size.width),
        (before.left(), before.size.width),
        "the clicked tile stays under the pointer"
    );
    assert_eq!(
        tiles.tile(0).unwrap().left(),
        lead_before.left(),
        "the grid does not pan"
    );
    tiles.finish();
}
