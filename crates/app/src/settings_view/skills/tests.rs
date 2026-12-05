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
async fn skill_detail_toggle_preserves_the_definition_and_shows_its_source(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let fixture = skills_test_fixture();
    let directory = fixture.source.path.as_ref().unwrap().join("sample");
    std::fs::create_dir_all(&directory).unwrap();
    let file = directory.join("SKILL.md");
    std::fs::write(
        &file,
        "---\nname: sample\ndescription: Sample skill\n---\nKeep this body.",
    )
    .unwrap();
    let slot = Rc::new(RefCell::new(None));
    let capture = slot.clone();
    let data = fixture.data.clone();
    let project = fixture.project_a;
    let (_root, window) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| SkillsView::new(Some(data), Some(project), window, cx));
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().unwrap();
    window
        .real_condition(&view, "sample skill loaded", |view, _| {
            view.snapshot.as_ref().is_some_and(|snapshot| {
                snapshot
                    .definitions
                    .iter()
                    .any(|item| item.name == "sample")
            })
        })
        .await;
    let target = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("View sample skill details"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(target, gpui::Modifiers::default());
    window
        .real_condition(&view, "skill detail opened", |view, _| {
            view.detail.is_some()
        })
        .await;
    let source_label = format!(
        "Project · {}",
        discover::safe_path_text(&file.canonicalize().unwrap())
    );
    let toggle = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some(source_label.as_str())),
            "full safe source is accessible"
        );
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Disable sample"))
            .expect("detail has enabled toggle")
            .bounds()
            .center()
    });
    window.simulate_click(toggle, gpui::Modifiers::default());
    window
        .real_condition(&view, "skill disabled", |view, _| {
            !view.busy
                && !view.loading
                && view.snapshot.as_ref().is_some_and(|snapshot| {
                    snapshot.definitions.iter().any(|item| {
                        item.name == "sample" && item.status == SkillDefinitionStatus::Disabled
                    })
                })
        })
        .await;
    let enable = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Enable sample"))
            .expect("detail reflects disabled state")
            .bounds()
            .center()
    });
    std::fs::write(
        &file,
        "---\nname: sample\ndescription: Changed skill\n---\nChanged body.",
    )
    .unwrap();
    window.simulate_click(enable, gpui::Modifiers::default());
    let snapshots = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Couldn’t save the skill setting."))
                && items.iter().any(|item| item.label() == Some("Retry"))
        },
    )
    .await;
    assert!(
        snapshots.iter().any(|item| item.label() == Some("Retry")),
        "failed stale revision offers explicit Retry"
    );
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(9));
    window.run_until_parked();
    window.update(|window, cx| {
        use crate::toast_stack::ToastWindowExt as _;
        window.draw(cx).clear(cx);
        assert!(!window.has_toast::<SkillToggleToast>(cx));
        assert_eq!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .filter(|item| item.visible() && item.label() == Some("Retry"))
                .count(),
            1
        );
        let failure = view.read(cx).toggle_retry.as_ref().unwrap();
        let (identity, revision) = &failure.target;
        let detail = view.read(cx).detail.as_ref().unwrap();
        assert_eq!(identity, &detail.identity);
        assert_eq!(revision, &detail.revision);
        assert!(failure.enabled);
    });
    window
        .real_condition(&view, "changed revision refreshed", |view, _| {
            !view.loading
                && view.snapshot.as_ref().is_some_and(|snapshot| {
                    snapshot.definitions.iter().any(|item| {
                        item.name == "sample"
                            && Some(&item.revision)
                                != view.detail.as_ref().map(|detail| &detail.revision)
                    })
                })
        })
        .await;
    let done = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Done"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(done, gpui::Modifiers::default());
    let reopen = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("View sample skill details"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(reopen, gpui::Modifiers::default());
    window
        .real_condition(&view, "fresh skill detail opened", |view, _| {
            view.detail.is_some()
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Enable sample")),
            "fresh user action sees refreshed revision"
        );
    });
    let delete = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Delete definition…"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(delete, gpui::Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let safe_path = discover::safe_path_text(&file.canonicalize().unwrap());
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some(safe_path.as_str())),
            "confirmation identifies the exact definition"
        );
    });
    assert!(
        file.exists(),
        "disable and opening confirmation leave the definition intact"
    );
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn tab_reveals_skills_controls_in_a_short_window(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::default());
    });
    let fixture = skills_test_fixture();
    let (settings, window) = cx.add_window_view(super::super::SettingsView::new);
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    window.update(|window, cx| {
        settings.update(cx, |settings, cx| {
            settings.set_project_context(Some(fixture.project_a), cx);
            settings.set_runtime_state(Some(fixture.data.clone()), false, cx);
            settings.select_page(super::super::SettingsPage::Skills, cx);
            settings.focus_page_entry(window, cx);
        })
    });
    let skills = window.update(|_, cx| settings.read(cx).skills.clone().unwrap());
    window
        .real_condition(&skills, "skills loaded", |skills, _| {
            !skills.loading && skills.snapshot.is_some()
        })
        .await;
    window.update(|window, cx| {
        use gpui::Focusable as _;
        skills
            .read(cx)
            .filter
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
    });
    let mut found_row = false;
    let mut found_folders = false;
    let mut found_install = false;
    for _ in 0..30 {
        window.simulate_keystrokes("tab");
        let result = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
            let viewport = settings.read(cx).scroll.bounds();
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| {
                    item.focused() == Some(true)
                        && item.label().is_some_and(|label| {
                            label.starts_with("View ") && label.ends_with(" skill details")
                                || label.starts_with("Manage skill folders")
                                || label == "Allow Hull and teammates to install skills"
                        })
                })
                .map(|item| (viewport, item.bounds(), item.label().unwrap().to_owned()))
        });
        if let Some((viewport, bounds, label)) = result {
            assert!(
                bounds.top() >= viewport.top() && bounds.bottom() <= viewport.bottom(),
                "focused {label} at {bounds:?} outside {viewport:?}"
            );
            if label.starts_with("View ") {
                found_row = true;
            } else if label.starts_with("Manage skill folders") {
                found_folders = true;
            } else {
                found_install = true;
                break;
            }
        }
    }
    assert!(found_row, "Tab reaches a skill row");
    assert!(found_folders, "Tab reaches Manage skill folders");
    assert!(found_install, "Tab reaches the install switch");
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn open_skill_folders_shows_sources_loaded_after_opening(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let fixture = skills_test_fixture();
    let slot = Rc::new(RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = cx.add_window_view(move |window, cx| {
        let settings = cx.new(|cx| super::super::SettingsView::new(window, cx));
        *capture.borrow_mut() = Some(settings.clone());
        gpui_kit::base::Root::new(settings, window, cx)
    });
    let settings = slot.borrow().clone().unwrap();
    window.update(|window, cx| {
        settings.update(cx, |settings, cx| {
            settings.select_page(super::super::SettingsPage::Skills, cx);
        });
        window.draw(cx).clear(cx);
    });
    let trigger = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Manage skill folders…"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(trigger, gpui::Modifiers::default());
    window.update(|window, cx| {
        assert!(gpui_component::WindowExt::has_active_dialog(window, cx));
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(items.iter().any(|item| item.label() == Some("Done")));
        assert!(
            !items.iter().any(|item| item.label() == Some("Add folder")),
            "an unavailable snapshot must not offer folder registration"
        );
        settings.update(cx, |settings, cx| {
            settings.set_project_context(Some(fixture.project_a), cx);
            settings.set_runtime_state(Some(fixture.data.clone()), false, cx);
        });
    });
    let skills = window.update(|_, cx| settings.read(cx).skills.clone().unwrap());
    window
        .real_condition(
            &skills,
            "skill source loaded while dialog is open",
            |view, _| has_loaded_source(view, &fixture.source.id),
        )
        .await;
    let snapshots = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items.iter().any(|item| {
                item.label()
                    .is_some_and(|label| label.starts_with("Remove Project skill folder:"))
            })
        },
    )
    .await;
    assert!(snapshots.iter().any(|item| item.label() == Some("Done")));
}

#[gpui::test]
async fn skill_folder_retry_keeps_keyboard_focus_inside_the_dialog(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::default());
    });
    let fixture = skills_test_fixture();
    let slot = Rc::new(RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = cx.add_window_view(move |window, cx| {
        let settings = cx.new(|cx| super::super::SettingsView::new(window, cx));
        *capture.borrow_mut() = Some(settings.clone());
        gpui_kit::base::Root::new(settings, window, cx)
    });
    let settings = slot.borrow().clone().unwrap();
    window.update(|_, cx| {
        settings.update(cx, |settings, cx| {
            settings.set_project_context(Some(ProjectId::new()), cx);
            settings.set_runtime_state(Some(fixture.data.clone()), false, cx);
            settings.select_page(super::super::SettingsPage::Skills, cx);
        });
    });
    let skills = window.update(|_, cx| settings.read(cx).skills.clone().unwrap());
    window
        .real_condition(&skills, "skill folders read fails", |view, _| {
            !view.loading && view.snapshot.is_none() && view.error.is_some()
        })
        .await;
    let trigger = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Manage skill folders…"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(trigger, gpui::Modifiers::default());
    let mut retry_focused = false;
    for _ in 0..10 {
        window.simulate_keystrokes("tab");
        retry_focused = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Retry") && item.focused() == Some(true))
        });
        if retry_focused {
            break;
        }
    }
    assert!(retry_focused, "Retry is reachable by keyboard");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| { item.label() == Some("Retry") && item.focused() == Some(true) }),
            "Retry keeps focus across a redraw"
        );
    });
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(gpui_component::WindowExt::has_active_dialog(window, cx));
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| { item.label() == Some("Done") && item.focused() == Some(true) }),
            "Retry hands keyboard focus to Done"
        );
    });
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        assert!(!gpui_component::WindowExt::has_active_dialog(window, cx));
    });
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn skill_folders_dialog_keeps_many_sources_reachable_in_a_short_window(
    cx: &mut gpui::TestAppContext,
) {
    check_skill_folder_focus_wrap(cx, true).await;
}

#[gpui::test]
async fn healthy_dark_skill_folders_reveal_add_folder_on_tab_wrap(cx: &mut gpui::TestAppContext) {
    check_skill_folder_focus_wrap(cx, false).await;
}

async fn check_skill_folder_focus_wrap(cx: &mut gpui::TestAppContext, failed: bool) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::default());
    });
    let fixture = skills_test_fixture();
    for index in 0..8 {
        let path = fixture._root.path().join("project-a").join(if index == 0 {
            "extra-\u{202e}skills-0".to_owned()
        } else {
            format!("extra-skills-{index}")
        });
        std::fs::create_dir(&path).unwrap();
        fixture
            .executor
            .block_on(
                fixture
                    .runtime
                    .register_skill_source(SkillSourceScope::Project(fixture.project_a), &path),
            )
            .unwrap();
    }
    let slot = Rc::new(RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = cx.add_window_view(move |window, cx| {
        let settings = cx.new(|cx| super::super::SettingsView::new(window, cx));
        *capture.borrow_mut() = Some(settings.clone());
        gpui_kit::base::Root::new(settings, window, cx)
    });
    let settings = slot.borrow().clone().unwrap();
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    window.update(|window, cx| {
        settings.update(cx, |settings, cx| {
            settings.set_project_context(Some(fixture.project_a), cx);
            settings.set_runtime_state(Some(fixture.data.clone()), false, cx);
            settings.select_page(super::super::SettingsPage::Skills, cx);
            settings.focus_page_entry(window, cx);
        });
    });
    let skills = window.update(|_, cx| settings.read(cx).skills.clone().unwrap());
    if !failed {
        window.update(|_, cx| {
            crate::theme::Theme::set_active(gpui::WindowAppearance::Dark, false, cx);
        });
    }
    window
        .real_condition(&skills, "skill sources loaded", |view, _| {
            !view.loading
                && view
                    .snapshot
                    .as_ref()
                    .is_some_and(|snapshot| snapshot.sources.len() >= 9)
        })
        .await;
    window.update(|window, cx| {
        if failed {
            skills.update(cx, |view, cx| {
                view.error = Some("Unable to load folders".into());
                cx.notify();
            });
        }
        use gpui::Focusable as _;
        skills
            .read(cx)
            .filter
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
    });
    let mut opened = false;
    for _ in 0..30 {
        window.simulate_keystrokes("tab");
        let focused = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| {
                    item.focused() == Some(true)
                        && item
                            .label()
                            .is_some_and(|label| label.starts_with("Manage skill folders"))
                })
                .map(|item| item.bounds())
        });
        if focused.is_some() {
            window.simulate_keystrokes("enter");
            window.simulate_event(gpui::KeyUpEvent {
                keystroke: gpui::Keystroke::parse("enter").unwrap(),
            });
            opened = true;
            break;
        }
    }
    assert!(opened, "Tab reaches Manage skill folders");
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| items.iter().any(|item| item.label() == Some("Add folder")),
    )
    .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let done = snapshots
            .iter()
            .find(|item| item.label() == Some("Done"))
            .expect("dialog footer is rendered");
        assert!(
            done.bounds().bottom() <= window.bounds().size.height,
            "Done {:?} is below the short window",
            done.bounds()
        );
    });
    if !failed {
        let description = window.debug_bounds("skill-folder-description").unwrap();
        let list = window.debug_bounds("skill-folder-list").unwrap();
        let add = window.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| item.label() == Some("Add folder"))
                .unwrap()
                .bounds()
        });
        assert!(
            description.right() <= add.left() || description.bottom() <= add.top(),
            "description {description:?} and Add {add:?} must not overlap"
        );
        assert!(
            list.top() >= add.bottom().max(description.bottom()),
            "folder list follows the header"
        );
    }
    let mut reached_sources = 0;
    let mut reached_done = false;
    for _ in 0..30 {
        window.simulate_keystrokes("tab");
        let (focused, footer_top, viewport) = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
            let snapshots = gpui_kit::base::test_support::snapshots(window);
            let footer = snapshots
                .iter()
                .find(|item| item.label() == Some("Done"))
                .unwrap()
                .bounds()
                .top();
            let focused = snapshots.into_iter().find_map(|item| {
                if item.focused() == Some(true) {
                    item.label().map(|label| (label.to_owned(), item.bounds()))
                } else {
                    None
                }
            });
            (focused, footer, skills.read(cx).folder_scroll.bounds())
        });
        if let Some((label, bounds)) = focused {
            if label == "Add folder" {
                assert!(
                    bounds.top() >= viewport.top() + gpui::px(3.),
                    "focused Add folder has no room for its top ring: {bounds:?}, {viewport:?}"
                );
            } else if label.starts_with("Remove Project skill folder:") {
                assert!(
                    label.contains(fixture._root.path().to_string_lossy().as_ref()),
                    "full folder path must be accessible: {label}"
                );
                assert!(
                    !label.contains('\u{202e}'),
                    "bidi controls must not appear in accessible path"
                );
                let ring_right = bounds.right() + gpui::px(crate::theme::spacing::XXS);
                let overlay = window.debug_bounds("scrollbar-overlay").unwrap();
                let track_left = overlay.right() - gpui_component::scroll::Scrollbar::width();
                assert!(
                    ring_right <= track_left,
                    "focused Remove ring intersects scrollbar track: {bounds:?}, {viewport:?}"
                );
                assert!(
                    bounds.bottom() <= footer_top,
                    "focused folder action {bounds:?} is under the footer"
                );
                reached_sources += 1;
            } else if label == "Done" {
                reached_done = true;
                break;
            }
        }
    }
    assert!(
        reached_sources >= 9,
        "Tab reaches all nine removable sources"
    );
    assert!(reached_done, "Tab reaches Done after the source actions");
    if failed {
        let mut reached_retry = false;
        for _ in 0..6 {
            window.simulate_keystrokes("tab");
            let found = window.update(|window, cx| {
                window.draw(cx).clear(cx);
                window.simulate_next_frame(cx);
                window.draw(cx).clear(cx);
                let viewport = skills.read(cx).folder_scroll.bounds();
                gpui_kit::base::test_support::snapshots(window)
                    .into_iter()
                    .find(|item| item.label() == Some("Retry") && item.focused() == Some(true))
                    .map(|item| (item.bounds(), viewport))
            });
            if let Some((bounds, viewport)) = found {
                assert!(
                    bounds.top() >= viewport.top() && bounds.bottom() <= viewport.bottom(),
                    "focused Retry {bounds:?} outside viewport {viewport:?}"
                );
                reached_retry = true;
                break;
            }
        }
        assert!(reached_retry, "Tab wraps to Retry");
    }
    let mut wrapped_to_add = false;
    for _ in 0..20 {
        window.simulate_keystrokes("tab");
        let found = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
            let viewport = skills.read(cx).folder_scroll.bounds();
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| item.label() == Some("Add folder") && item.focused() == Some(true))
                .map(|item| (item.bounds(), viewport))
        });
        if let Some((bounds, viewport)) = found {
            let inset = gpui::px(crate::theme::spacing::XXS);
            assert!(
                bounds.right() + inset <= viewport.right(),
                "focused Add folder ring crosses scroll clip: {bounds:?}, {viewport:?}"
            );
            let overlay = window.debug_bounds("scrollbar-overlay").unwrap();
            let track_left = overlay.right() - gpui_component::scroll::Scrollbar::width();
            assert!(
                bounds.right() + inset <= track_left,
                "focused Add folder ring intersects scrollbar track: {bounds:?}, {viewport:?}"
            );
            assert!(
                bounds.top() >= viewport.top() + inset
                    && bounds.bottom() <= viewport.bottom() - inset,
                "focused Add folder {bounds:?} outside scroll viewport {viewport:?}"
            );
            wrapped_to_add = true;
            break;
        }
    }
    assert!(wrapped_to_add, "Tab wraps from Done to Add folder");
    let mut reverse_reached_source = false;
    for _ in 0..6 {
        window.simulate_keystrokes("shift-tab");
        let found = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
            let viewport = skills.read(cx).folder_scroll.bounds();
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| {
                    item.focused() == Some(true)
                        && item
                            .label()
                            .is_some_and(|label| label.starts_with("Remove Project skill folder:"))
                })
                .map(|item| (item.bounds(), viewport))
        });
        if let Some((bounds, viewport)) = found {
            let overlay = window.debug_bounds("scrollbar-overlay").unwrap();
            assert!(bounds.top() >= viewport.top() && bounds.bottom() <= viewport.bottom());
            assert!(
                bounds.right() + gpui::px(crate::theme::spacing::XXS)
                    <= overlay.right() - gpui_component::scroll::Scrollbar::width()
            );
            reverse_reached_source = true;
            break;
        }
    }
    assert!(
        reverse_reached_source,
        "reverse Tab reaches a visible source action"
    );
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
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
async fn stale_discover_read_retry_does_not_run_after_page_exit(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let fixture = skills_test_fixture();
    let (view, window) = mount_skills_view(cx, fixture.data.clone(), fixture.project_a);
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_active(true, cx);
            view.open_discover(window, cx);
        })
    });
    window
        .real_condition(&view, "Discover initial load", |view, cx| {
            view.discover
                .as_ref()
                .is_some_and(|discover| !discover.read(cx).loading)
        })
        .await;
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.discover.as_ref().unwrap().update(cx, |discover, _| {
                discover.read_error = Some(Rc::new(()));
            });
            view.sync_discover_read_toast(cx);
        })
    });
    window.run_until_parked();
    let retry = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some("Couldn’t load skill discovery."))
        );
        items
            .iter()
            .find(|item| item.label() == Some("Retry"))
            .unwrap()
            .bounds()
            .center()
    });
    window.update(|window, cx| {
        use gpui::InputEvent as _;
        window.dispatch_event(
            gpui::MouseDownEvent {
                position: retry,
                button: gpui::MouseButton::Left,
                click_count: 1,
                first_mouse: false,
                modifiers: gpui::Modifiers::default(),
            }
            .to_platform_input(),
            cx,
        );
        view.update(cx, |view, cx| view.set_active(false, cx));
        window.dispatch_event(
            gpui::MouseUpEvent {
                position: retry,
                button: gpui::MouseButton::Left,
                click_count: 1,
                modifiers: gpui::Modifiers::default(),
            }
            .to_platform_input(),
            cx,
        );
        let discover = view.read(cx).discover.as_ref().unwrap().read(cx);
        assert!(!discover.loading);
        assert!(discover.read_error.is_some());
    });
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

#[gpui::test]
async fn agent_install_setting_retry_recovers_without_a_toast(cx: &mut gpui::TestAppContext) {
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
    let retry = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Retry"))
            .map(|item| item.bounds().center())
            .expect("the setting recovery remains in the view without a toast")
    });
    window.simulate_click(retry, gpui::Modifiers::default());
    window
        .real_condition(&view, "Skills install permission retry", |view, _| {
            view.agent_install_enabled == Some(false) && view.agent_install_error.is_none()
        })
        .await;
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[gpui::test]
async fn agent_install_permission_is_off_by_default_and_persists_toggle(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let fixture = skills_test_fixture();
    let (view, window) = mount_skills_view(cx, fixture.data.clone(), fixture.project_a);
    window
        .real_condition(&view, "Skills install permission load", |view, _| {
            view.agent_install_enabled == Some(false)
        })
        .await;
    let switch = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Allow Hull and teammates to install skills"))
            .map(|item| item.bounds().center())
    });
    window.simulate_click(
        switch.expect("the persisted agent install switch is visible"),
        gpui::Modifiers::default(),
    );
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(view.agent_install_busy || view.agent_install_enabled == Some(true));
    });
    window
        .real_condition(&view, "Skills install permission save", |view, _| {
            view.agent_install_enabled == Some(true) && !view.agent_install_busy
        })
        .await;
    assert!(
        fixture
            .executor
            .block_on(fixture.runtime.github_skill_agent_install_enabled())
            .expect("the persisted setting is readable")
    );

    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.set_context(Some(fixture.data.clone()), Some(fixture.project_a), cx);
        });
    });
    window
        .real_condition(&view, "Skills install permission reload", |view, _| {
            view.agent_install_enabled == Some(true)
        })
        .await;
    fixture
        .runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("the scratch Runtime shuts down cleanly");
}
