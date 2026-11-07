use super::*;

#[gpui::test]
fn new_work_focus_restoration_returns_to_its_opener(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let opener = cx.focus_handle();
        let shell = cx.new(|cx| {
            super::AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(fixture_snapshot(AppScreen::NoSeats)),
                },
            )
        });
        opener.focus(window, cx);
        NewWorkFocusHarness { shell, opener }
    });

    window.update(|window, cx| {
        let (shell, opener) = {
            let harness = harness.read(cx);
            (harness.shell.clone(), harness.opener.clone())
        };
        shell.update(cx, |shell, cx| {
            shell.remember_new_work_focus(window, cx);
            shell.restore_focus_after_new_work(window, cx);
        });
        assert!(opener.contains_focused(window, cx));
    });
}

#[gpui::test]
fn escape_dismisses_import_notice_after_palette_and_sidebar_overlay(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let shell = cx.new(|cx| {
            super::AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(fixture_snapshot(AppScreen::Populated)),
                },
            )
        });
        PaletteActivationHarness { shell }
    });
    window.simulate_resize(size(px(760.), px(480.)));
    window.run_until_parked();

    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell.portable_import_notice = Some(super::PortableImportNotice {
                message: "Could not import this folder".to_owned(),
                choose_folder: true,
            });
            shell.palette.open();
            shell.focus_handle.focus(window, cx);
        });
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("escape");
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(!shell.palette.is_open());
        assert!(shell.portable_import_notice.is_some());
    });

    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell.toggle_sidebar_overlay(window, true, cx);
        });
    });
    window.run_until_parked();
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(shell.overlay_focus_handle.is_focused(window));
    });
    window.simulate_keystrokes("escape");
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(!shell.ui.roster.sidebar_overlay);
        assert!(shell.portable_import_notice.is_some());
    });

    window.simulate_keystrokes("escape");
    window.update(|_, cx| {
        assert!(
            harness
                .read(cx)
                .shell
                .read(cx)
                .portable_import_notice
                .is_none()
        );
    });

    for destination in [
        super::AppDestination::Inbox,
        super::AppDestination::HullConversation,
    ] {
        window.update(|window, cx| {
            let shell = harness.read(cx).shell.clone();
            shell.update(cx, |shell, cx| {
                shell.destination = destination;
                shell.portable_import_notice = Some(super::PortableImportNotice {
                    message: "Could not import this folder".to_owned(),
                    choose_folder: true,
                });
                shell.focus_handle.focus(window, cx);
            });
        });
        window.simulate_keystrokes("escape");
        window.update(|_, cx| {
            assert!(
                harness
                    .read(cx)
                    .shell
                    .read(cx)
                    .portable_import_notice
                    .is_none()
            );
        });
    }
}

#[gpui::test]
#[allow(
    clippy::too_many_lines,
    reason = "Shares one mounted shell to verify detail and voice Escape priority over import notices."
)]
fn inbox_detail_and_voice_consume_escape_before_import_notice(test_cx: &mut gpui::TestAppContext) {
    use crate::shell::runtime_data::RuntimeProjectData;
    use hull_core::{CommandId, ProjectId};
    use hull_runtime::{DecisionInboxFilter, Runtime, RuntimeCommand, Store};

    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));

    let root = tempfile::tempdir().expect("test data directory");
    let project = ProjectId::new();
    let runtime = Runtime::new(
        Store::open(root.path().join("inbox-import-notice.sqlite")).expect("test store"),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("test runtime");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test executor");
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Inbox import notice test".into(),
            root: Some(root.path().to_owned()),
        }))
        .expect("test project");
    let data = RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        project,
        "Inbox import notice test",
    );
    let (harness, window) = test_cx.add_window_view(move |window, cx| {
        let shell = cx.new(|cx| {
            super::AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(fixture_snapshot(AppScreen::NoSeats)),
                },
            )
        });
        let inbox = cx.new(|cx| {
            crate::decisions_view::DecisionsView::new(
                data,
                DecisionInboxFilter::WaitingOnYou,
                window,
                cx,
            )
        });
        inbox.update(cx, |inbox, cx| inbox.open_detail_for_test(window, cx));
        shell.update(cx, |shell, _| {
            shell.destination = super::AppDestination::Inbox;
            shell.inbox = Some(inbox.clone());
            shell.portable_import_notice = Some(super::PortableImportNotice {
                message: "Could not import this folder".to_owned(),
                choose_folder: true,
            });
        });
        PaletteActivationHarness { shell }
    });

    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_keystrokes("escape");
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(
            !shell
                .inbox
                .as_ref()
                .expect("mounted inbox")
                .read(cx)
                .shell_should_defer_escape()
        );
        assert!(shell.portable_import_notice.is_some());
    });

    window.simulate_keystrokes("escape");
    window.update(|_, cx| {
        assert!(
            harness
                .read(cx)
                .shell
                .read(cx)
                .portable_import_notice
                .is_none()
        );
    });

    window.simulate_resize(size(px(1280.), px(900.)));
    for recording in [false, true] {
        let cancellation = window.update(|window, cx| {
            let shell = harness.read(cx).shell.clone();
            let inbox = shell.read(cx).inbox.clone().expect("mounted inbox");
            shell.update(cx, |shell, cx| {
                shell.portable_import_notice = Some(super::PortableImportNotice {
                    message: "Keep this notice while cancelling voice".to_owned(),
                    choose_folder: true,
                });
                cx.notify();
            });
            inbox.update(cx, |inbox, cx| {
                inbox.seed_active_voice_for_escape_test(project, recording, window, cx)
            })
        });
        window.update(|window, cx| window.draw(cx).clear(cx));
        window.simulate_keystrokes("escape");
        window.update(|_, cx| {
            assert!(
                cancellation.is_cancelled(),
                "Escape must cancel active voice"
            );
            assert!(
                harness
                    .read(cx)
                    .shell
                    .read(cx)
                    .portable_import_notice
                    .is_some(),
                "voice cancellation must not dismiss the import notice"
            );
        });
        window.simulate_keystrokes("escape");
        window.update(|_, cx| {
            assert!(
                harness
                    .read(cx)
                    .shell
                    .read(cx)
                    .portable_import_notice
                    .is_none()
            );
        });
    }
}
