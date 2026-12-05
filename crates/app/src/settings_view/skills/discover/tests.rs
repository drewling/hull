use super::*;
use crate::test_wait::RealCondition as _;
use futures_util::FutureExt as _;
use hull_core::ProjectId;
use hull_runtime::{HostProviderRouteSettings, Runtime, ShutdownMode, SkillSourceScope};
use std::{cell::RefCell, rc::Rc, time::Duration};

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises repository listing and removal through the mounted Discover view."
)]
async fn discover_lists_registered_sources_and_removes_only_the_selected_registration(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
    let project = ProjectId::new();
    let data = RuntimeHostData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        HostProviderRouteSettings::default(),
    );
    let repository = GitHubSkillRepositoryId {
        owner: "example-org".to_owned(),
        repo: "skills".to_owned(),
    };
    let add = executor.block_on(runtime.add_github_skill_repository("example-org/skills".into()));
    assert!(matches!(add, Ok(GitHubSkillRepositoryAddOutcome::Added(_))));

    let view_data = data.clone();
    let (window_handle, view) = cx
        .update(|cx| {
            gpui_kit::open_window(gpui::WindowOptions::default(), cx, move |window, cx| {
                let parent = cx.new(|cx| SkillsView::new(None, None, window, cx));
                let parent = parent.downgrade();
                cx.new(|cx| DiscoverSkillsView::new(Some(view_data), None, parent, window, cx))
            })
        })
        .expect("the mounted Discover window opens with a component Root");
    let mut window = gpui::VisualTestContext::from_window(window_handle, cx);
    eprintln!("Discover phase: initial repository load wait");
    window
        .real_condition(&view, "Discover initial repository load", |view, _| {
            !view.loading
                && view.repositories.as_ref().is_some_and(|repositories| {
                    repositories
                        .sources
                        .iter()
                        .any(|source| source.id == repository)
                })
        })
        .await;
    let rendered = crate::notification_test_support::wait_for_rendered_view(
        &mut window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Manage repositories"))
        },
    )
    .await;
    let add_repository = rendered
        .iter()
        .find(|item| item.label() == Some("Add repository"))
        .expect("Add repository action")
        .bounds()
        .center();
    window.simulate_click(add_repository, gpui::Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(gpui_component::WindowExt::has_active_dialog(window, cx));
        let items = gpui_kit::base::test_support::snapshots(window);
        let add = items
            .iter()
            .find(|item| item.label() == Some("Add and scan"))
            .expect("repository action");
        assert_eq!(add.disabled(), Some(true));
        assert!(add.bounds().size.width <= gpui::px(134.0));
    });
    window.update(|window, cx| {
        use gpui::Focusable as _;
        view.read(cx)
            .repository_input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
    });
    window.simulate_input("example-org/another");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items.iter().any(|item| {
                item.label() == Some("Add and scan") && item.disabled() != Some(true)
            }),
            "typing a repository enables Add and scan"
        );
    });
    window.simulate_keystrokes("escape");
    let rendered = crate::notification_test_support::wait_for_rendered_view(
        &mut window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Manage repositories"))
        },
    )
    .await;
    window.simulate_click(
        rendered
            .iter()
            .find(|item| item.label() == Some("Manage repositories"))
            .unwrap()
            .bounds()
            .center(),
        gpui::Modifiers::default(),
    );
    let rendered = crate::notification_test_support::wait_for_rendered_view(
        &mut window,
        Duration::from_secs(5),
        |items| items.iter().any(|item| item.label() == Some("Remove")),
    )
    .await;
    let remove_action = rendered
        .iter()
        .find(|item| item.label() == Some("Remove"))
        .unwrap();
    eprintln!(
        "Discover selected Remove snapshot: role={:?}, path={:?}, label={:?}",
        remove_action.role(),
        remove_action.path(),
        remove_action.label(),
    );
    let mut remove_center = remove_action.bounds().center();
    // The first simulated click can land before the freshly drawn layout has registered the Remove
    // handler (CI log: no task started after the click). Re-draw, re-find the action and click
    // again until the removal visibly starts (busy, a task, an error or an emptied list: an error is never retried over or cleared, so a genuine failure still fails the test below); removing a registration twice is harmless.
    for attempt in 0..5 {
        window.simulate_click(remove_center, gpui::Modifiers::default());
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let mut started = false;
        while std::time::Instant::now() < deadline {
            window.run_until_parked();
            started = window.update(|_, cx| {
                let view = view.read(cx);
                view.busy
                    || view.task.is_some()
                    || view.error.is_some()
                    || view
                        .repositories
                        .as_ref()
                        .is_some_and(|repositories| repositories.sources.is_empty())
            });
            if started {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if started {
            break;
        }
        eprintln!(
            "Discover Remove click {attempt} did not start the removal; redrawing and retrying"
        );
        window.update(|window, cx| window.draw(cx).clear(cx));
        let rendered = crate::notification_test_support::wait_for_rendered_view(
            &mut window,
            Duration::from_secs(5),
            |items| items.iter().any(|item| item.label() == Some("Remove")),
        )
        .await;
        remove_center = rendered
            .iter()
            .find(|item| item.label() == Some("Remove"))
            .unwrap()
            .bounds()
            .center();
    }
    let immediate_state = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.loading,
            view.busy,
            view.error.is_some(),
            view.task.is_some(),
        )
    });
    eprintln!(
        "Discover state immediately after Remove click: loading={}, busy={}, error_present={}, task_present={}",
        immediate_state.0, immediate_state.1, immediate_state.2, immediate_state.3
    );
    eprintln!("Discover phase: post-remove repository refresh wait");
    let mut last_state = None;
    let wait_for_refresh = window.real_condition(
        &view,
        "Discover post-remove repository refresh",
        |view, _| {
            let state = (
                view.loading,
                view.busy,
                view.repositories
                    .as_ref()
                    .map(|repositories| repositories.sources.len()),
                view.error.is_some(),
                view.task.is_some(),
            );
            if last_state != Some(state) {
                eprintln!(
                    "Discover post-remove state: loading={}, busy={}, sources={:?}, error_present={}, task_present={}",
                    state.0, state.1, state.2, state.3, state.4
                );
                last_state = Some(state);
            }
            !view.loading
                && view
                    .repositories
                    .as_ref()
                    .is_some_and(|repositories| repositories.sources.is_empty())
        },
    );
    if let Err(panic) = std::panic::AssertUnwindSafe(wait_for_refresh)
        .catch_unwind()
        .await
    {
        let state = window.update(|_, cx| {
            let view = view.read(cx);
            (
                view.loading,
                view.busy,
                view.repositories
                    .as_ref()
                    .map(|repositories| repositories.sources.len()),
                view.error.is_some(),
                view.task.is_some(),
            )
        });
        eprintln!(
            "Discover post-remove timeout snapshot: loading={}, busy={}, sources={:?}, error_present={}, task_present={}, condition_met={}",
            state.0,
            state.1,
            state.2,
            state.3,
            state.4,
            !state.0 && state.2 == Some(0)
        );
        std::panic::resume_unwind(panic);
    }
    let repositories = executor
        .block_on(runtime.github_skill_repositories())
        .unwrap();
    eprintln!(
        "Runtime repository list after Remove: {:?}",
        repositories
            .sources
            .iter()
            .map(|source| &source.id)
            .collect::<Vec<_>>()
    );
    assert!(repositories.sources.is_empty());
    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("the scratch Runtime shuts down cleanly");
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises the Discover-to-Runtime no-write destination preview caller."
)]
async fn discover_uses_runtime_preview_before_install_confirmation(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_reduce_motion(true);
    });
    let root = tempfile::tempdir().unwrap();
    let long_parent = std::iter::repeat_n("nested", 80)
        .collect::<Vec<_>>()
        .join("/");
    let destination_root = root.path().join(long_parent).join("skills");
    std::fs::create_dir_all(&destination_root).unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
    let source = executor
        .block_on(runtime.register_skill_source(SkillSourceScope::User, &destination_root))
        .unwrap();
    let registered_root = source.path.clone().expect("registered source path");
    let repository = GitHubSkillRepositoryId {
        owner: "example-org".to_owned(),
        repo: "skills".to_owned(),
    };
    executor
        .block_on(runtime.add_github_skill_repository("example-org/skills".into()))
        .unwrap();
    let candidate = preview_candidate(repository.clone());
    let data = RuntimeHostData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        ProjectId::new(),
        HostProviderRouteSettings::default(),
    );
    let view_slot = Rc::new(RefCell::new(None));
    let view_for_window = view_slot.clone();
    let view_data = data.clone();
    let (_root, window) = cx.add_window_view(move |window, cx| {
        let parent = cx.new(|cx| SkillsView::new(None, None, window, cx));
        let view = cx.new(|cx| {
            DiscoverSkillsView::new(
                Some(view_data.clone()),
                None,
                parent.downgrade(),
                window,
                cx,
            )
        });
        *view_for_window.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = view_slot.borrow().clone().expect("mounted Discover view");
    window
        .real_condition(&view, "Discover source and destination load", |view, _| {
            !view.loading && view.destinations.iter().any(|item| item.id == source.id)
        })
        .await;
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.scans = vec![GitHubSkillScan {
                repository: GitHubSkillRepository {
                    id: repository.clone(),
                    canonical_url: "https://github.com/example-org/skills".to_owned(),
                },
                status: hull_runtime::skills::discovery::GitHubSkillScanStatus::Complete,
                candidates: vec![candidate.clone()],
            }];
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    let add = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Add"))
            .expect("candidate offers Add")
            .bounds()
            .center()
    });
    window.simulate_click(add, gpui::Modifiers::default());
    window.update(|window, cx| {
        use gpui::InputEvent as _;

        window.draw(cx).clear(cx);
        assert!(gpui_component::WindowExt::has_active_dialog(window, cx));
        let check = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| {
                item.label() == Some("Check destination")
                    && item.visible()
                    && item.disabled() != Some(true)
            })
            .expect("dialog offers an enabled Check destination")
            .bounds();
        assert!(check.size.width <= gpui::px(160.0));

        // Keep measurement and both hit tests on the same entrance frame.
        window.dispatch_event(
            gpui::MouseDownEvent {
                position: check.center(),
                modifiers: gpui::Modifiers::default(),
                button: gpui::MouseButton::Left,
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        window.dispatch_event(
            gpui::MouseUpEvent {
                position: check.center(),
                modifiers: gpui::Modifiers::default(),
                button: gpui::MouseButton::Left,
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
        let discover = view.read(cx);
        assert!(
            discover.busy
                && discover.install.as_ref().is_some_and(|install| {
                    matches!(install.state, CandidateInstallState::Previewing)
                }),
            "clicking the measured Check destination at {check:?} starts Runtime preview"
        );
        assert!(
            gpui_component::WindowExt::has_active_dialog(window, cx),
            "checking the destination keeps the dialog open"
        );
    });
    window
        .real_condition(&view, "Discover initial install preview", |view, _| {
            !view.busy
                && view.install.as_ref().is_some_and(|install| {
                    matches!(install.state, CandidateInstallState::Ready { .. })
                })
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(gpui_component::WindowExt::has_active_dialog(window, cx));
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Add skill") && item.disabled() != Some(true)),
            "ready preview exposes explicit Add skill"
        );
    });
    let target_path_slot = Rc::new(RefCell::new(None));
    let target_path_for_check = target_path_slot.clone();
    window.update(|_, cx| {
        let Some(install) = view.read(cx).install.as_ref() else {
            panic!("the Runtime preview is retained for confirmation");
        };
        let CandidateInstallState::Ready { target_path, .. } = &install.state else {
            panic!("the Runtime preview is ready");
        };
        assert_eq!(target_path.parent(), Some(registered_root.as_path()));
        assert!(target_path.to_string_lossy().chars().count() > 512);
        assert!(super::safe_path_text(target_path).ends_with("/example-skill"));
        assert!(!target_path.exists());
        *target_path_for_check.borrow_mut() = Some(target_path.clone());
    });
    let target_path = target_path_slot
        .borrow()
        .clone()
        .expect("Runtime preview target path");
    window.update(|window, cx| {
        gpui_component::WindowExt::close_dialog(window, cx);
        view.update(cx, |view, cx| {
            view.install = None;
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    let add = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Add"))
            .expect("candidate offers Add")
            .bounds()
            .center()
    });
    window.simulate_click(add, gpui::Modifiers::default());
    window.simulate_keystrokes("enter");
    window
        .real_condition(&view, "keyboard destination preview", |view, _| {
            !view.busy
                && view.install.as_ref().is_some_and(|install| {
                    matches!(install.state, CandidateInstallState::Ready { .. })
                })
        })
        .await;
    let (ready, data) = window.update(|window, cx| {
        gpui_component::WindowExt::close_dialog(window, cx);
        view.update(cx, |view, cx| {
            let ready = view.install.take().unwrap();
            let data = view.data.take();
            cx.notify();
            (ready, data)
        })
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    let add = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Add"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(add, gpui::Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Check destination"))
        );
        view.update(cx, |view, cx| {
            view.install = Some(ready);
            cx.notify();
        });
        window.dispatch_action(
            Box::new(gpui_component::dialog::Confirm { secondary: false }),
            cx,
        );
    });
    window.run_until_parked();
    window.update(|_, cx| {
        assert!(
            matches!(
                view.read(cx).install.as_ref().map(|install| &install.state),
                Some(CandidateInstallState::Ready { .. })
            ),
            "a stale Check cannot become Add"
        );
        view.update(cx, |view, cx| {
            view.data = data;
            cx.notify();
        });
    });
    window.update(|window, cx| {
        gpui_component::WindowExt::close_dialog(window, cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let add = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Review add"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(add, gpui::Modifiers::default());
    let second_path = root.path().join("alternate-skills");
    std::fs::create_dir(&second_path).unwrap();
    let second = executor
        .block_on(runtime.register_skill_source(SkillSourceScope::User, &second_path))
        .unwrap();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.destinations.push(second.clone());
            cx.notify();
        });
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let picker = window.update(|window, _| {
        let items = gpui_kit::base::test_support::snapshots(window);
        let item = items
            .iter()
            .find(|item| {
                item.label()
                    .is_some_and(|label| label.starts_with("User ·"))
            })
            .expect("destination picker");
        item.bounds().center()
    });
    window.simulate_click(picker, gpui::Modifiers::default());
    let second_item = window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        items
            .iter()
            .find(|item| {
                item.label()
                    .is_some_and(|label| label.ends_with("/alternate-skills"))
            })
            .unwrap_or_else(|| {
                panic!(
                    "second destination: {:?}",
                    items
                        .iter()
                        .filter_map(|item| item.label())
                        .collect::<Vec<_>>()
                )
            })
            .bounds()
            .center()
    });
    window.simulate_click(second_item, gpui::Modifiers::default());
    window.update(|window, cx| {
        assert!(
            gpui_component::WindowExt::has_active_dialog(window, cx),
            "changing destination keeps the dialog open"
        );
    });
    window
        .real_condition(&view, "second destination preview", |view, _| {
            !view.busy
                && view.install.as_ref().is_some_and(|install| {
                    install.destination.id == second.id
                        && matches!(install.state, CandidateInstallState::Ready { .. })
                })
        })
        .await;
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            let source = view
                .destinations
                .iter_mut()
                .find(|source| source.id == second.id)
                .unwrap();
            source.path = Some(root.path().join("changed-source"));
            cx.notify();
        });
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some("Check destination"))
        );
        assert!(
            !items.iter().any(|item| item.label() == Some("Add skill")),
            "changed source must be checked again"
        );
        view.update(cx, |view, cx| {
            *view
                .destinations
                .iter_mut()
                .find(|source| source.id == second.id)
                .unwrap() = second.clone();
            cx.notify();
        });
    });
    let first_preview = executor
        .block_on(runtime.preview_discovered_github_skill_install(
            candidate.clone(),
            GitHubSkillDestination {
                scope: SkillSourceScope::User,
                source_id: source.id.clone(),
            },
        ))
        .unwrap();
    let GitHubSkillInstallPreviewOutcome::Ready(first_preview) = first_preview else {
        panic!("first destination remains available");
    };
    let data = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Add skill") && item.disabled() != Some(true))
        );
        let data = view.update(cx, |view, cx| {
            view.install = Some(CandidateInstall {
                candidate: candidate.clone(),
                destination: source.clone(),
                state: CandidateInstallState::Ready {
                    preview: first_preview,
                    target_path: target_path.clone(),
                },
            });
            let data = view.data.take();
            cx.notify();
            data
        });
        window.dispatch_action(
            Box::new(gpui_component::dialog::Confirm { secondary: false }),
            cx,
        );
        data
    });
    window.run_until_parked();
    window.update(|_, cx| {
        assert!(
            matches!(
                view.read(cx).install.as_ref().map(|install| &install.state),
                Some(CandidateInstallState::Ready { .. })
            ),
            "a stale Add cannot target a different destination"
        );
        view.update(cx, |view, _| view.data = data);
    });
    std::fs::create_dir(&target_path).unwrap();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.preview_install(candidate.clone(), source.clone(), cx)
        });
    });
    window
        .real_condition(&view, "Discover conflict preview", |view, _| {
            !view.busy
                && matches!(
                    view.install.as_ref().map(|install| &install.state),
                    Some(CandidateInstallState::Conflict(path)) if path == &target_path
                )
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(gpui_component::WindowExt::has_active_dialog(window, cx));
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some("Check destination"))
        );
        assert!(!items.iter().any(|item| item.label() == Some("Add skill")));
    });
    assert!(std::fs::read_dir(&target_path).unwrap().next().is_none());
    executor
        .block_on(runtime.remove_github_skill_repository(repository))
        .unwrap();
    window.update(|_, cx| {
        view.update(cx, |view, cx| view.preview_install(candidate, source, cx));
    });
    window
        .real_condition(
            &view,
            "Discover preview rejection after repository removal",
            |view, _| {
                !view.busy
                    && matches!(
                        view.install.as_ref().map(|install| &install.state),
                        Some(CandidateInstallState::PreviewRejected(
                            hull_runtime::skills::discovery::GitHubSkillInstallIssue::SourceNotAdded
                        ))
                    )
            },
        )
        .await;
    assert!(std::fs::read_dir(&target_path).unwrap().next().is_none());
    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("the scratch Runtime shuts down cleanly");
}

#[gpui::test]
async fn incomplete_scan_shows_one_toast_and_retains_candidates(cx: &mut gpui::TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let slot = Rc::new(RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = cx.add_window_view(move |window, cx| {
        let parent = cx.new(|cx| SkillsView::new(None, None, window, cx));
        let view = cx.new(|cx| DiscoverSkillsView::new(None, None, parent.downgrade(), window, cx));
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().unwrap();
    let repository = GitHubSkillRepositoryId {
        owner: "scratch".into(),
        repo: "skills".into(),
    };
    let candidate = preview_candidate(repository.clone());
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.apply_scan(
                GitHubSkillScan {
                    repository: GitHubSkillRepository {
                        id: repository,
                        canonical_url: "https://example.invalid/scratch".into(),
                    },
                    status: hull_runtime::skills::discovery::GitHubSkillScanStatus::Incomplete(
                        hull_runtime::skills::discovery::GitHubSkillScanIssue::InvalidResponse,
                    ),
                    candidates: vec![candidate],
                },
                window,
                cx,
            )
        });
        window.draw(cx).clear(cx);
    });
    window.update(|window, cx| {
        use crate::toast_stack::ToastWindowExt as _;
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert_eq!(window.toasts(cx).len(), 1);
        assert!(
            snapshots
                .iter()
                .any(|item| item.label() == Some("Some skills may be missing."))
        );
        assert!(snapshots.iter().any(|item| item.label() == Some("Retry")));
        assert_eq!(
            view.read(cx).filtered_candidates("").first().unwrap().name,
            "example-skill"
        );
        assert!(!snapshots.iter().any(|item| {
            item.label()
                .is_some_and(|label| label.contains("scan incomplete:"))
        }));
        assert_eq!(view.read(cx).scans.first().unwrap().candidates.len(), 1);
    });
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Verifies a failed destination refresh remains visible after prior success."
)]
async fn discover_keeps_partial_refresh_error_after_prior_success(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let destination_root = root.path().join("skills");
    std::fs::create_dir(&destination_root).unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
    let source = executor
        .block_on(runtime.register_skill_source(SkillSourceScope::User, &destination_root))
        .unwrap();
    let repository = GitHubSkillRepositoryId {
        owner: "example-org".to_owned(),
        repo: "skills".to_owned(),
    };
    executor
        .block_on(runtime.add_github_skill_repository("example-org/skills".into()))
        .unwrap();
    let sources_path = root.path().join("skill-sources.json");
    let sources = std::fs::read(&sources_path).unwrap();
    let data = RuntimeHostData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        ProjectId::new(),
        HostProviderRouteSettings::default(),
    );
    let parent_slot = Rc::new(RefCell::new(None));
    let parent_for_window = parent_slot.clone();
    let view_slot = Rc::new(RefCell::new(None));
    let view_for_window = view_slot.clone();
    let view_data = data.clone();
    let (_root, window) = cx.add_window_view(move |window, cx| {
        let parent = cx.new(|cx| SkillsView::new(None, None, window, cx));
        parent.update(cx, |parent, _| parent.active = true);
        *parent_for_window.borrow_mut() = Some(parent.clone());
        let view = cx.new(|cx| {
            DiscoverSkillsView::new(
                Some(view_data.clone()),
                None,
                parent.downgrade(),
                window,
                cx,
            )
        });
        *view_for_window.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = view_slot.borrow().clone().expect("mounted Discover view");
    window
        .real_condition(
            &view,
            "Discover sources load before destination refresh failure",
            |view, _| {
                !view.loading
                    && view.repositories.as_ref().is_some_and(|repositories| {
                        repositories
                            .sources
                            .iter()
                            .any(|item| item.id == repository)
                    })
                    && view.destinations.iter().any(|item| item.id == source.id)
            },
        )
        .await;

    std::fs::write(&sources_path, b"{").unwrap();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.set_context(Some(data.clone()), None, cx)
        });
    });
    window
        .real_condition(
            &view,
            "Discover partial destination refresh error",
            |view, _| !view.loading && view.read_error.is_some(),
        )
        .await;
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(view.repositories.as_ref().is_some_and(|repositories| {
            repositories
                .sources
                .iter()
                .any(|item| item.id == repository)
        }));
        assert!(view.destinations.iter().any(|item| item.id == source.id));
        assert!(view.read_error.is_some());
    });
    let retry = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Retry"))
            .map(|item| item.bounds().center())
            .expect("skill discovery retry is visible in the page")
    });
    std::fs::write(&sources_path, sources).unwrap();
    window.simulate_click(retry, gpui::Modifiers::default());
    window
        .real_condition(&view, "Skill discovery retry", |view, _| {
            !view.loading && view.read_error.is_none()
        })
        .await;
    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("the scratch Runtime shuts down cleanly");
}

#[gpui::test]
async fn discover_cannot_leave_while_non_cancellable_install_is_running(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let parent_slot = Rc::new(RefCell::new(None));
    let parent_for_window = parent_slot.clone();
    let (_root, window) = cx.add_window_view(move |window, cx| {
        let parent = cx.new(|cx| SkillsView::new(None, None, window, cx));
        *parent_for_window.borrow_mut() = Some(parent.clone());
        gpui_kit::base::Root::new(parent, window, cx)
    });
    let parent = parent_slot.borrow().clone().expect("mounted Skills view");
    window.update(|window, cx| {
        parent.update(cx, |view, cx| view.open_discover(window, cx));
    });
    let child = window
        .update(|_, cx| parent.read(cx).discover.clone())
        .expect("Discover view opened");
    let candidate = preview_candidate(GitHubSkillRepositoryId {
        owner: "example-org".to_owned(),
        repo: "skills".to_owned(),
    });
    let scratch = tempfile::tempdir().unwrap();
    let destination_path = scratch.path().join("skills");
    let destination = SkillSourceView {
        id: hull_runtime::skills::SkillSourceId("fixture-source".to_owned()),
        scope: Some(SkillSourceScope::User),
        path: Some(destination_path.clone()),
        kind: hull_runtime::SkillSourceKind::Custom,
        availability: hull_runtime::SkillSourceAvailability::Available,
        can_unregister: true,
    };
    window.update(|_, cx| {
        child.update(cx, |view, cx| {
            view.install = Some(CandidateInstall {
                candidate,
                destination,
                state: CandidateInstallState::Installing(destination_path.join("example-skill")),
            });
            view.busy = true;
            view.back_to_skills(cx);
            cx.notify();
        });
        assert!(parent.read(cx).discover.is_some());
    });
    let rendered = crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Back to skills") && item.disabled() == Some(true))
        },
    )
    .await;
    assert!(
        rendered
            .iter()
            .any(|item| item.label() == Some("Back to skills") && item.disabled() == Some(true))
    );
}

struct SiblingDialogTriggerHarness {
    opens: [Rc<std::cell::Cell<usize>>; 2],
    keyboard_clicks: [Rc<std::cell::Cell<usize>>; 2],
}

impl gpui::Render for SiblingDialogTriggerHarness {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{InteractiveElement as _, IntoElement as _, ParentElement as _, Styled as _};
        gpui::div()
            .tab_group()
            .flex()
            .flex_col()
            .children((0..2).map(|index| {
                let opens = self.opens[index].clone();
                let keyboard_clicks = self.keyboard_clicks[index].clone();
                let label = if index == 0 {
                    "First trigger"
                } else {
                    "Second trigger"
                };
                let button =
                    gpui_component::button::Button::new(format!("sibling-trigger-{index}"))
                        .label(label)
                        .w(gpui::px(120.))
                        .h(gpui::px(40.))
                        .on_click(move |event, _, _| {
                            if matches!(event, gpui::ClickEvent::Keyboard(_)) {
                                keyboard_clicks.set(keyboard_clicks.get() + 1);
                            }
                        });
                gpui_kit::base::DialogTrigger::new(
                    gpui::ElementId::named_usize("sibling-dialog-trigger", index),
                    button,
                )
                .on_open(move |_, _| opens.set(opens.get() + 1))
                .into_any_element()
            }))
    }
}

#[gpui::test]
fn sibling_dialog_triggers_have_distinct_ids_and_release_independently(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(crate::theme::init_test_app);
    let opens = [
        Rc::new(std::cell::Cell::new(0)),
        Rc::new(std::cell::Cell::new(0)),
    ];
    let keyboard_clicks = [
        Rc::new(std::cell::Cell::new(0)),
        Rc::new(std::cell::Cell::new(0)),
    ];
    let (_, cx) = cx.add_window_view({
        let opens = opens.clone();
        let keyboard_clicks = keyboard_clicks.clone();
        move |_, _| SiblingDialogTriggerHarness {
            opens,
            keyboard_clicks,
        }
    });
    let (first, second) = cx.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let first = snapshots
            .iter()
            .find(|item| item.label() == Some("First trigger"))
            .expect("first trigger is mounted");
        let second = snapshots
            .iter()
            .find(|item| item.label() == Some("Second trigger"))
            .expect("second trigger is mounted");
        let first_id = gpui::ElementId::named_usize("sibling-dialog-trigger", 0);
        let second_id = gpui::ElementId::named_usize("sibling-dialog-trigger", 1);
        assert!(first.path().contains(&first_id));
        assert!(second.path().contains(&second_id));
        assert!(!first.path().contains(&second_id));
        assert!(!second.path().contains(&first_id));
        (first.bounds().center(), second.bounds().center())
    });

    cx.simulate_mouse_down(first, gpui::MouseButton::Left, Default::default());
    cx.simulate_mouse_move(second, Some(gpui::MouseButton::Left), Default::default());
    cx.simulate_mouse_up(second, gpui::MouseButton::Left, Default::default());
    assert_eq!([opens[0].get(), opens[1].get()], [0, 0]);
    cx.simulate_click(first, Default::default());
    cx.simulate_click(second, Default::default());
    assert_eq!([opens[0].get(), opens[1].get()], [1, 1]);
}

#[gpui::test]
fn sibling_dialog_triggers_preserve_enter_and_space(cx: &mut gpui::TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let opens = [
        Rc::new(std::cell::Cell::new(0)),
        Rc::new(std::cell::Cell::new(0)),
    ];
    let keyboard_clicks = [
        Rc::new(std::cell::Cell::new(0)),
        Rc::new(std::cell::Cell::new(0)),
    ];
    let (_, window) = cx.add_window_view({
        let opens = opens.clone();
        let keyboard_clicks = keyboard_clicks.clone();
        move |window, cx| {
            let harness = cx.new(|_| SiblingDialogTriggerHarness {
                opens,
                keyboard_clicks,
            });
            gpui_kit::base::Root::new(harness, window, cx)
        }
    });
    window.update(|window, cx| {
        window.activate_window();
        window.draw(cx).clear(cx);
    });

    for index in 0..2 {
        window.update(|window, cx| {
            window.focus_next(cx);
            window.draw(cx).clear(cx);
            let expected_label = if index == 0 {
                "First trigger"
            } else {
                "Second trigger"
            };
            assert!(
                gpui_kit::base::test_support::snapshots(window)
                    .iter()
                    .any(|item| {
                        item.label() == Some(expected_label) && item.focused() == Some(true)
                    })
            );
        });
        for (key, expected_clicks) in [("enter", 1), ("space", 2)] {
            let keystroke = gpui::Keystroke::parse(key).expect("valid test key");
            window.simulate_event(gpui::KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            });
            window.simulate_event(gpui::KeyUpEvent { keystroke });
            assert_eq!(
                keyboard_clicks[index].get(),
                expected_clicks,
                "{key} activation"
            );
            assert_eq!(opens[index].get(), 0, "keyboard remains child-button-owned");
        }
    }
}

#[test]
fn github_source_link_encodes_candidate_path_under_fixed_host() {
    let repository = GitHubSkillRepositoryId {
        owner: "example-org".to_owned(),
        repo: "skills".to_owned(),
    };
    let mut candidate = preview_candidate(repository);
    candidate.skill_path = "skills/skill name".to_owned();
    let Some(url) = super::source::candidate_source_url(&candidate) else {
        panic!("a validated candidate has a source URL");
    };
    assert_eq!(url.scheme(), "https");
    assert_eq!(url.host_str(), Some("github.com"));
    assert_eq!(
        url.path(),
        format!(
            "/example-org/skills/tree/{}/skills/skill%20name",
            candidate.commit_sha
        )
    );
    candidate.skill_path = "skills/../private".to_owned();
    assert!(super::source::candidate_source_url(&candidate).is_none());
}

#[test]
fn destination_preview_keeps_the_complete_long_target_component() {
    let target = std::path::PathBuf::from(format!(
        "/skills/{}final-skill\u{202e}",
        "nested/".repeat(80)
    ));
    let visible = super::safe_path_text(&target);
    assert!(visible.chars().count() > 512);
    assert!(
        visible.ends_with("/final-skill"),
        "the preview must retain the complete final target component: {visible}"
    );
    assert!(!visible.contains('\u{202e}'));
}

#[test]
fn destination_preview_strips_invisible_path_characters_from_root() {
    let invisible =
        "\u{200b}\u{200c}\u{200d}\u{2060}\u{2061}\u{2062}\u{2063}\u{2064}\u{2065}\u{feff}";
    let target = std::path::PathBuf::from(format!("/Skills{invisible}/Nested/skill"));

    assert_eq!(super::safe_path_text(&target), "/Skills/Nested/skill");
}

fn preview_candidate(repository: GitHubSkillRepositoryId) -> GitHubSkillCandidate {
    GitHubSkillCandidate {
        repository,
        commit_sha: "a".repeat(40),
        tree_sha: "b".repeat(40),
        directory_tree_sha: "c".repeat(40),
        skill_path: "example-skill".to_owned(),
        skill_blob_sha: "d".repeat(40),
        name: "example-skill".to_owned(),
        description: "A locally-previewed fixture candidate.".to_owned(),
        file_count: 1,
        total_bytes: 64,
    }
}
