use super::*;
use crate::test_wait::RealCondition as _;
use hull_core::ProjectId;
use hull_runtime::skills::SkillSourceId;
use hull_runtime::{
    HostProviderRouteSettings, Runtime, ShutdownMode, SkillSourceScope, SkillSourceView,
    open_project_free_host_runtime,
};
use std::{cell::RefCell, rc::Rc};

struct SkillsTestFixture {
    _root: tempfile::TempDir,
    runtime: Runtime,
    executor: tokio::runtime::Runtime,
    data: RuntimeHostData,
    project_a: ProjectId,
    project_b: ProjectId,
    source: SkillSourceView,
}

fn skills_test_fixture() -> SkillsTestFixture {
    let root = tempfile::tempdir().unwrap();
    let project_a = ProjectId::new();
    let project_b = ProjectId::new();
    let project_a_root = root.path().join("project-a");
    let project_b_root = root.path().join("project-b");
    std::fs::create_dir(&project_a_root).unwrap();
    std::fs::create_dir(&project_b_root).unwrap();
    let project_a_root = project_a_root.canonicalize().unwrap();
    let project_b_root = project_b_root.canonicalize().unwrap();
    let skills_root = project_a_root.join("skills");
    std::fs::create_dir(&skills_root).unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let environment = executor.block_on(crate::runtime_data::test_support::test_shell_environment(
        root.path(),
    ));
    let runtime = executor
        .block_on(open_project_free_host_runtime(root.path(), environment))
        .unwrap()
        .runtime;
    executor
        .block_on(runtime.create_project(project_a, "Project A".into(), project_a_root))
        .unwrap();
    executor
        .block_on(runtime.create_project(project_b, "Project B".into(), project_b_root))
        .unwrap();
    let source = executor
        .block_on(runtime.register_skill_source(SkillSourceScope::Project(project_a), &skills_root))
        .unwrap();
    let data = RuntimeHostData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project_a,
        HostProviderRouteSettings::default(),
    );
    SkillsTestFixture {
        _root: root,
        runtime,
        executor,
        data,
        project_a,
        project_b,
        source,
    }
}

fn has_loaded_source(view: &SkillsView, source_id: &SkillSourceId) -> bool {
    !view.loading
        && view.snapshot.as_ref().is_some_and(|snapshot| {
            snapshot
                .sources
                .iter()
                .any(|source| &source.id == source_id)
        })
}

fn loaded_source(view: &SkillsView, source_id: &SkillSourceId) -> SkillSourceView {
    view.snapshot
        .as_ref()
        .and_then(|snapshot| {
            snapshot
                .sources
                .iter()
                .find(|source| &source.id == source_id)
                .cloned()
        })
        .expect("the project source is loaded")
}

#[gpui::test]
async fn project_switch_clears_old_sources_before_refresh_and_rejects_stale_removal(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let fixture = skills_test_fixture();
    let source_id = fixture.source.id.clone();
    let view_slot = Rc::new(RefCell::new(None));
    let view_for_window = view_slot.clone();
    let view_data = fixture.data.clone();
    let project = fixture.project_a;
    let (_root, window) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| SkillsView::new(Some(view_data.clone()), Some(project), window, cx));
        *view_for_window.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = view_slot.borrow().clone().expect("mounted Skills view");
    window
        .real_condition(&view, "Skills initial source load", |view, _| {
            has_loaded_source(view, &source_id)
        })
        .await;
    let stale_source = window.update(|_, cx| loaded_source(view.read(cx), &source_id));

    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.set_project(Some(fixture.project_b), cx);
            assert!(view.snapshot.is_none());
            assert!(view.loading);
            view.unregister_folder(stale_source, cx);
            assert!(!view.busy);
        });
    });
    window
        .real_condition(&view, "Skills project switch refresh", |view, _| {
            !view.loading && view.snapshot.is_some()
        })
        .await;
    let snapshot = fixture
        .executor
        .block_on(
            fixture
                .runtime
                .skill_management_snapshot(Some(fixture.project_a)),
        )
        .unwrap();
    assert!(
        snapshot
            .sources
            .iter()
            .any(|source| source.id == fixture.source.id)
    );
    fixture
        .runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("the scratch Runtime shuts down cleanly");
}

#[gpui::test]
async fn folder_picker_discards_a_project_selection_after_context_changes(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let fixture = skills_test_fixture();
    let slot = Rc::new(RefCell::new(None));
    let capture = slot.clone();
    let data = fixture.data.clone();
    let project = fixture.project_a;
    let (_, window) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| SkillsView::new(Some(data.clone()), Some(project), window, cx));
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().unwrap();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.register_folder(SkillSourceScope::Project(fixture.project_b), cx);
        })
    });
    assert!(
        !window.did_prompt_for_paths(),
        "a stale project cannot open the picker"
    );
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.register_folder(SkillSourceScope::Project(fixture.project_a), cx);
            assert!(view.busy);
        })
    });
    assert!(window.did_prompt_for_paths());
    window
        .update(|_, cx| view.update(cx, |view, cx| view.set_project(Some(fixture.project_b), cx)));
    let selected = fixture._root.path().join("stale-selection");
    std::fs::create_dir(&selected).unwrap();
    let selected = selected.canonicalize().unwrap();
    window.simulate_path_prompt_response(|_| Some(vec![selected.clone()]));
    window
        .real_condition(&view, "stale folder picker drains", |view, _| !view.busy)
        .await;
    let snapshot = fixture
        .executor
        .block_on(
            fixture
                .runtime
                .skill_management_snapshot(Some(fixture.project_a)),
        )
        .unwrap();
    assert!(
        !snapshot
            .sources
            .iter()
            .any(|source| source.path.as_deref() == Some(selected.as_path()))
    );
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.register_folder(SkillSourceScope::User, cx)
        })
    });
    assert!(window.did_prompt_for_paths());
    window
        .update(|_, cx| view.update(cx, |view, cx| view.set_project(Some(fixture.project_a), cx)));
    let user_folder = fixture._root.path().join("user-selection");
    std::fs::create_dir(&user_folder).unwrap();
    let user_folder = user_folder.canonicalize().unwrap();
    window.simulate_path_prompt_response(|_| Some(vec![user_folder.clone()]));
    window
        .real_condition(&view, "user folder picker completes", |view, _| !view.busy)
        .await;
    let snapshot = fixture
        .executor
        .block_on(fixture.runtime.skill_management_snapshot(None))
        .unwrap();
    assert!(
        snapshot
            .sources
            .iter()
            .any(|source| source.path.as_deref() == Some(user_folder.as_path()))
    );
    fixture
        .runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("scratch runtime shuts down");
}

#[gpui::test]
async fn user_folder_picker_does_not_write_to_a_replaced_host(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let original = skills_test_fixture();
    let replacement = skills_test_fixture();
    let slot = Rc::new(RefCell::new(None));
    let capture = slot.clone();
    let data = original.data.clone();
    let (_, window) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| SkillsView::new(Some(data.clone()), None, window, cx));
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().unwrap();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.register_folder(SkillSourceScope::User, cx)
        })
    });
    assert!(window.did_prompt_for_paths());
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.set_context(Some(replacement.data.clone()), None, cx)
        })
    });
    let selected = original._root.path().join("stale-user-selection");
    std::fs::create_dir(&selected).unwrap();
    let selected = selected.canonicalize().unwrap();
    window.simulate_path_prompt_response(|_| Some(vec![selected.clone()]));
    window
        .real_condition(&view, "stale host picker drains", |view, _| !view.busy)
        .await;
    let snapshot = original
        .executor
        .block_on(original.runtime.skill_management_snapshot(None))
        .unwrap();
    assert!(
        !snapshot
            .sources
            .iter()
            .any(|source| source.path.as_deref() == Some(selected.as_path()))
    );
    original
        .runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("original scratch runtime shuts down");
    replacement
        .runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("replacement scratch runtime shuts down");
}

#[gpui::test]
async fn failed_project_refresh_keeps_the_old_project_snapshot_cleared(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let fixture = skills_test_fixture();
    let view_slot = Rc::new(RefCell::new(None));
    let view_for_window = view_slot.clone();
    let view_data = fixture.data.clone();
    let project = fixture.project_a;
    let (_root, window) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| SkillsView::new(Some(view_data.clone()), Some(project), window, cx));
        *view_for_window.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = view_slot.borrow().clone().expect("mounted Skills view");
    window
        .real_condition(
            &view,
            "Skills initial source load before malformed config",
            |view, _| has_loaded_source(view, &fixture.source.id),
        )
        .await;
    let stale_source = window.update(|_, cx| loaded_source(view.read(cx), &fixture.source.id));
    fixture
        .runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("the scratch Runtime shuts down cleanly");

    window
        .update(|_, cx| view.update(cx, |view, cx| view.set_project(Some(fixture.project_b), cx)));
    window
        .real_condition(&view, "Skills malformed source config error", |view, _| {
            !view.loading && view.error.is_some()
        })
        .await;
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            assert!(view.snapshot.is_none());
            view.unregister_folder(stale_source, cx);
            assert!(!view.busy);
            assert!(
                view.error
                    .as_ref()
                    .is_some_and(|message| !message.is_empty())
            );
        });
    });
}

fn mount_skills_view(
    cx: &mut gpui::TestAppContext,
    data: RuntimeHostData,
    project: ProjectId,
) -> (gpui::Entity<SkillsView>, &mut gpui::VisualTestContext) {
    let view_slot = Rc::new(RefCell::new(None));
    let view_for_window = view_slot.clone();
    let (_root, window) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| SkillsView::new(Some(data.clone()), Some(project), window, cx));
        *view_for_window.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = view_slot.borrow().clone().expect("mounted Skills view");
    (view, window)
}

#[gpui::test]
async fn stale_permission_read_retry_does_not_become_a_write(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let fixture = skills_test_fixture();
    let (view, window) = mount_skills_view(cx, fixture.data.clone(), fixture.project_a);
    window
        .real_condition(&view, "Skills install permission load", |view, _| {
            view.agent_install_enabled == Some(false)
        })
        .await;
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.set_active(true, cx);
            view.agent_install_enabled = None;
            view.agent_install_error = Some("Couldn’t load the setting.".into());
            view.agent_install_retry = None;
            cx.notify();
        });
    });
    window.run_until_parked();
    let retry = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Retry"))
            .expect("read Retry is visible")
            .bounds()
    });
    window.update(|window, cx| {
        use gpui::InputEvent as _;
        view.update(cx, |view, _| {
            view.agent_install_error = Some("Couldn’t save the setting.".into());
            view.agent_install_retry = Some(true);
        });
        window.dispatch_event(
            gpui::MouseDownEvent {
                position: retry.center(),
                button: gpui::MouseButton::Left,
                click_count: 1,
                first_mouse: false,
                modifiers: gpui::Modifiers::default(),
            }
            .to_platform_input(),
            cx,
        );
        window.dispatch_event(
            gpui::MouseUpEvent {
                position: retry.center(),
                button: gpui::MouseButton::Left,
                click_count: 1,
                modifiers: gpui::Modifiers::default(),
            }
            .to_platform_input(),
            cx,
        );
    });
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(!view.agent_install_busy);
        assert_eq!(view.agent_install_retry, Some(true));
    });
    assert!(
        !fixture
            .executor
            .block_on(fixture.runtime.github_skill_agent_install_enabled())
            .unwrap()
    );
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
