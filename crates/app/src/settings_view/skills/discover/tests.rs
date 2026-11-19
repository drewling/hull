use super::*;
use hull_core::ProjectId;
use hull_runtime::{HostProviderRouteSettings, Runtime, ShutdownMode, SkillSourceScope, Store};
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
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let runtime = Runtime::new(store, root.path().join("artifacts"), vec![], vec![]).unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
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

    let view_slot = Rc::new(RefCell::new(None));
    let view_for_window = view_slot.clone();
    let view_data = data.clone();
    let (_root, window) = cx.add_window_view(move |window, cx| {
        let parent = cx.new(|cx| SkillsView::new(None, None, window, cx));
        let parent = parent.downgrade();
        let view_data = view_data.clone();
        let view = cx.new(|cx| DiscoverSkillsView::new(Some(view_data), None, parent, window, cx));
        *view_for_window.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = view_slot.borrow().clone().expect("mounted Discover view");
    window
        .condition(&view, |view, _| {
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
        window,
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
        window,
        Duration::from_secs(5),
        |items| items.iter().any(|item| item.label() == Some("Remove")),
    )
    .await;
    window.simulate_click(
        rendered
            .iter()
            .find(|item| item.label() == Some("Remove"))
            .unwrap()
            .bounds()
            .center(),
        gpui::Modifiers::default(),
    );
    window
        .condition(&view, |view, _| {
            !view.loading
                && view
                    .repositories
                    .as_ref()
                    .is_some_and(|repositories| repositories.sources.is_empty())
        })
        .await;
    let repositories = executor
        .block_on(runtime.github_skill_repositories())
        .unwrap();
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
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let destination_root = root.path().join("skills");
    std::fs::create_dir(&destination_root).unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let runtime = Runtime::new(store, root.path().join("artifacts"), vec![], vec![]).unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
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
        .condition(&view, |view, _| {
            !view.loading && view.destinations.iter().any(|item| item.id == source.id)
        })
        .await;
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.preview_install(candidate.clone(), source.clone(), cx)
        });
    });
    window
        .condition(&view, |view, _| {
            !view.busy
                && matches!(
                    view.install.as_ref().map(|install| &install.state),
                    Some(CandidateInstallState::Ready { .. })
                )
        })
        .await;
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
        assert!(!target_path.exists());
        *target_path_for_check.borrow_mut() = Some(target_path.clone());
    });
    let target_path = target_path_slot
        .borrow()
        .clone()
        .expect("Runtime preview target path");
    std::fs::create_dir(&target_path).unwrap();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.preview_install(candidate.clone(), source.clone(), cx)
        });
    });
    window
        .condition(&view, |view, _| {
            !view.busy
                && matches!(
                    view.install.as_ref().map(|install| &install.state),
                    Some(CandidateInstallState::Conflict(path)) if path == &target_path
                )
        })
        .await;
    assert!(std::fs::read_dir(&target_path).unwrap().next().is_none());
    executor
        .block_on(runtime.remove_github_skill_repository(repository))
        .unwrap();
    window.update(|_, cx| {
        view.update(cx, |view, cx| view.preview_install(candidate, source, cx));
    });
    window
        .condition(&view, |view, _| {
            !view.busy
                && matches!(
                    view.install.as_ref().map(|install| &install.state),
                    Some(CandidateInstallState::PreviewRejected(
                        hull_runtime::skills::discovery::GitHubSkillInstallIssue::SourceNotAdded
                    ))
                )
        })
        .await;
    assert!(std::fs::read_dir(&target_path).unwrap().next().is_none());
    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("the scratch Runtime shuts down cleanly");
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
