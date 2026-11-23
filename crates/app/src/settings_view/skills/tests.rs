use super::*;
use crate::test_wait::RealCondition as _;
use hull_core::ProjectId;
use hull_runtime::skills::SkillSourceId;
use hull_runtime::{
    HostProviderRouteSettings, Runtime, ShutdownMode, SkillSourceScope, SkillSourceView, Store,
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
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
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
    store
        .create_project(project_a, "Project A", &project_a_root)
        .unwrap();
    store
        .create_project(project_b, "Project B", &project_b_root)
        .unwrap();
    let runtime = Runtime::new(store, root.path().join("artifacts"), vec![], vec![]).unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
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
        .real_condition(
            &view,
            std::time::Duration::from_secs(3),
            "Skills initial source load",
            |view, _| has_loaded_source(view, &source_id),
        )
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
        .real_condition(
            &view,
            std::time::Duration::from_secs(3),
            "Skills project switch refresh",
            |view, _| !view.loading && view.snapshot.is_some(),
        )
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
            std::time::Duration::from_secs(3),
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
        .real_condition(
            &view,
            std::time::Duration::from_secs(3),
            "Skills malformed source config error",
            |view, _| !view.loading && view.error.is_some(),
        )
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
