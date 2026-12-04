use super::AppShell;
use crate::test_wait::RealCondition as _;

mod tests;
use gpui::{AppContext as _, Modifiers};
use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

pub(super) fn controlled_shell(root: &Path, body: &str) -> std::path::PathBuf {
    let shell = root.join("login-shell");
    std::fs::write(
        &shell,
        format!("#!/bin/sh\n[ \"$1\" = -l ] && [ \"$2\" = -c ] || exit 9\n{body}\n"),
    )
    .unwrap();
    std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o700)).unwrap();
    shell
}

fn initialized_scratch_launch(
    test_cx: &mut gpui::TestAppContext,
    root: &Path,
    shell: &Path,
) -> crate::launch::AppLaunch {
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::load_from_path(
            root.join("keymap.json"),
        ));
    });
    scratch_launch(root, shell)
}

pub(super) fn mount_shell_with_toasts(
    test_cx: &mut gpui::TestAppContext,
    launch: crate::launch::AppLaunch,
) -> (gpui::Entity<AppShell>, &mut gpui::VisualTestContext) {
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let mounted = slot.clone();
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let shell = cx.new(|cx| AppShell::new(window, cx, launch));
        *mounted.borrow_mut() = Some(shell.clone());
        gpui_kit::base::Root::new(shell, window, cx)
    });
    let shell = slot.borrow().clone().expect("mounted shell");
    (shell, window)
}

fn seed_scratch_projects(root: &Path, count: usize) -> Vec<(hull_core::ProjectId, PathBuf)> {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = executor
        .block_on(hull_runtime::Runtime::open_local(root))
        .unwrap();
    (0..count)
        .map(|index| {
            let project_root = root.join(format!("fixture-{index:02}"));
            std::fs::create_dir_all(&project_root).unwrap();
            let project = hull_core::ProjectId::new();
            let result = executor
                .block_on(runtime.create_project(
                    project,
                    format!("Fixture project {index:02}"),
                    project_root.clone(),
                ))
                .unwrap();
            assert_eq!(result, hull_core::ProjectCreationOutcome::Created(project));
            (project, project_root)
        })
        .collect()
}

fn failed_login_launch(
    test_cx: &mut gpui::TestAppContext,
    root: &Path,
    shell: &Path,
) -> crate::launch::AppLaunch {
    initialized_scratch_launch(test_cx, root, shell)
}

#[gpui::test]
fn rename_retry_rejects_stale_failure_and_draft(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = mount_shell_with_toasts(test_cx, launch);
    let project = hull_core::ProjectId::new();
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.runtime_host = None;
            shell.runtime_data = None;
            shell.rename_project(project, window, cx);
            shell.rename_input.update(cx, |input, cx| {
                input.set_value("First name", window, cx);
            });
        });
    });
    let (intent, first) = window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            let intent = shell.rename_dialog.as_ref().unwrap().1.clone();
            shell.save_project_rename(project, &intent, cx);
            let first = shell.rename_failure.as_ref().unwrap().0.clone();
            assert!(!shell.retry_project_rename((project, &intent, &first, "Other"), cx));
            (intent, first)
        })
    });
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.rename_input.update(cx, |input, cx| {
                input.replace_all("Edited", window, cx);
                input.replace_all("First name", window, cx);
            });
        });
    });
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            assert!(!shell.retry_project_rename((project, &intent, &first, "First name"), cx));
            shell.save_project_rename(project, &intent, cx);
            let second = shell.rename_failure.as_ref().unwrap().0.clone();
            assert!(!shell.retry_project_rename((project, &intent, &first, "First name"), cx));
            assert!(!shell.retry_project_rename(
                (hull_core::ProjectId::new(), &intent, &second, "First name"),
                cx
            ));
            assert!(shell.retry_project_rename((project, &intent, &second, "First name"), cx));
            let third = shell.rename_failure.as_ref().unwrap().0.clone();
            shell.cancel_project_rename(project, &intent, cx).unwrap();
            assert!(!shell.retry_project_rename((project, &intent, &third, "First name"), cx));
        });
    });
}

#[gpui::test]
fn rename_failure_notice_is_reachable_and_dismiss_preserves_draft(
    test_cx: &mut gpui::TestAppContext,
) {
    use gpui::Focusable as _;
    use std::time::Duration;
    let clock = test_cx.executor();
    clock.allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = mount_shell_with_toasts(test_cx, launch);
    let project = hull_core::ProjectId::new();
    window.simulate_resize(gpui::size(gpui::px(600.), gpui::px(350.)));
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.runtime_host = None;
            shell.runtime_data = None;
            shell.rename_project(project, window, cx);
            shell
                .rename_input
                .update(cx, |input, cx| input.set_value("Draft name", window, cx));
        });
    });
    let first = window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            let intent = shell.rename_dialog.as_ref().unwrap().1.clone();
            shell.save_project_rename(project, &intent, cx);
        });
        window.draw(cx).clear(cx);
        shell.read(cx).rename_failure.as_ref().unwrap().0.clone()
    });
    clock.advance_clock(Duration::from_secs(1));
    window.run_until_parked();
    let input_bounds = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Project name"))
            .unwrap()
            .bounds()
    });
    let scroll_bounds = window.debug_bounds("dialog-scroll-body").unwrap();
    assert!(input_bounds.top() - scroll_bounds.top() >= gpui::px(4.));
    assert!(scroll_bounds.bottom() - input_bounds.bottom() >= gpui::px(4.));
    let retry_bounds = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Retry"))
            .unwrap()
            .bounds()
    });
    window.simulate_click(retry_bounds.center(), Modifiers::default());
    window.update(|window, cx| {
        let view = shell.read(cx);
        assert!(!std::rc::Rc::ptr_eq(
            &first,
            &view.rename_failure.as_ref().unwrap().0
        ));
        assert_eq!(view.rename_input.read(cx).value(), "Draft name");
        assert_eq!(view.rename_project, Some(project));
        window.draw(cx).clear(cx);
    });
    assert!((0..32).any(|_| {
        window.simulate_keystrokes("tab");
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Dismiss") && item.focused() == Some(true))
        })
    }));
    let keystroke = gpui::Keystroke::parse("space").unwrap();
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(gpui::KeyUpEvent { keystroke });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let view = shell.read(cx);
        assert!(view.rename_failure.is_none());
        assert_eq!(view.rename_input.read(cx).value(), "Draft name");
        assert_eq!(view.rename_project, Some(project));
        assert!(
            view.rename_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        );
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Save") && item.disabled() != Some(true))
        );
    });
}

#[gpui::test]
fn owned_dialog_centers_in_shell_content_at_wide_and_narrow_widths(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    test_cx.update(|cx| cx.set_reduce_motion(true));
    let (shell, window) = mount_shell_with_toasts(test_cx, launch);
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(800.)));
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.rename_project(hull_core::ProjectId::new(), window, cx)
        });
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    for width in [1280., 760., 640.] {
        window.simulate_resize(gpui::size(gpui::px(width), gpui::px(800.)));
        window.update(|window, cx| window.draw(cx).clear(cx));
        let content = window.debug_bounds("shell-main-content").unwrap();
        let dialog = window.debug_bounds("dialog-0").unwrap();
        assert!((f32::from(content.center().x - dialog.center().x)).abs() < 1.);
        assert!(
            (f32::from(dialog.center().y - (content.top() + content.bottom()) / 2.)).abs() < 1.,
            "dialog {dialog:?}"
        );
        assert!(dialog.origin.x >= content.origin.x);
        assert!(dialog.origin.x + dialog.size.width <= content.origin.x + content.size.width);
    }
}

#[gpui::test]
fn owned_dialog_stays_centered_with_below_surface_and_compact_window(
    test_cx: &mut gpui::TestAppContext,
) {
    use gpui::{div, prelude::*, px, size};
    use gpui_component::WindowExt as _;

    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    test_cx.update(|cx| cx.set_reduce_motion(true));
    let (_, window) = mount_shell_with_toasts(test_cx, launch);
    window.simulate_resize(size(px(640.), px(800.)));
    window.update(|window, cx| {
        window.open_owned_dialog(cx, |dialog, _, _| {
            dialog.title("Probe").below_surface(
                div()
                    .debug_selector(|| "dialog-below-probe".into())
                    .h(px(48.)),
            )
        });
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    for height in [800., 300.] {
        window.simulate_resize(size(px(640.), px(height)));
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        let dialog = window.debug_bounds("dialog-0").unwrap();
        let below = window.debug_bounds("dialog-below-probe").unwrap();
        assert!(
            (f32::from(dialog.center().y - px((height + super::TITLEBAR_HEIGHT) / 2.))).abs() < 1.,
            "dialog {dialog:?}, below {below:?}, height {height}"
        );
        assert_eq!(below.top() - dialog.bottom(), px(16.));
        assert!(dialog.top() >= px(super::TITLEBAR_HEIGHT));
        assert!(below.bottom() <= px(height - 16.));
    }
    window.update(|window, cx| {
        window.close_dialog(cx);
        window.open_owned_dialog(cx, |dialog, _, _| {
            dialog
                .title("Tall")
                .child(div().h(px(800.)).child("Long content"))
                .below_surface(
                    div()
                        .debug_selector(|| "dialog-below-tall".into())
                        .h(px(48.)),
                )
        });
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    let dialog = window.debug_bounds("dialog-0").unwrap();
    let below = window.debug_bounds("dialog-below-tall").unwrap();
    assert!(
        dialog.top() >= px(super::TITLEBAR_HEIGHT),
        "dialog {dialog:?}"
    );
    assert_eq!(below.top() - dialog.bottom(), px(16.));
    assert!(below.bottom() <= px(284.), "below {below:?}");
}

#[gpui::test]
fn dialog_backdrop_dismisses_below_but_not_inside_titlebar(test_cx: &mut gpui::TestAppContext) {
    use gpui_component::WindowExt as _;
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (_, window) = mount_shell_with_toasts(test_cx, launch);
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(800.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.open_owned_dialog(cx, |dialog, _, _| dialog.title("Probe"));
        window.draw(cx).clear(cx);
    });
    window.simulate_click(
        gpui::point(gpui::px(400.), gpui::px(36.)),
        Modifiers::default(),
    );
    window.update(|window, cx| assert!(window.has_active_dialog(cx)));
    window.simulate_click(
        gpui::point(gpui::px(100.), gpui::px(45.)),
        Modifiers::default(),
    );
    window.update(|window, cx| assert!(!window.has_active_dialog(cx)));
}

#[gpui::test]
fn dismissing_preserved_data_toast_removes_it(test_cx: &mut gpui::TestAppContext) {
    use crate::toast_stack::ToastWindowExt as _;
    use std::time::Duration;

    let clock = test_cx.executor();
    clock.allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = mount_shell_with_toasts(test_cx, launch);
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.pending_data_reset_notice = Some("Previous data is preserved as backup.".into());
            shell.open_settings(window, cx);
            shell.focus_handle.focus(window, cx);
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    window.run_until_parked();
    window.update(|window, cx| assert_eq!(window.toasts(cx).len(), 1));
    assert!((0..32).any(|_| {
        window.simulate_keystrokes("tab");
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Dismiss") && item.focused() == Some(true))
        })
    }));
    let keystroke = gpui::Keystroke::parse("space").unwrap();
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(gpui::KeyUpEvent { keystroke });
    window.run_until_parked();
    clock.advance_clock(Duration::from_secs(9));
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(window.toasts(cx).is_empty());
    });
}

#[gpui::test]
fn preserved_data_notice_expires_without_a_persistent_banner(test_cx: &mut gpui::TestAppContext) {
    use crate::toast_stack::ToastWindowExt as _;
    use std::time::Duration;

    let clock = test_cx.executor();
    clock.allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = mount_shell_with_toasts(test_cx, launch);
    let message = "Previous data saved as backup.";
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.pending_data_reset_notice = Some(message.to_owned());
            shell.open_settings(window, cx);
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    window.run_until_parked();
    window.update(|window, cx| assert_eq!(window.toasts(cx).len(), 1));
    clock.advance_clock(Duration::from_secs(9));
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(window.toasts(cx).is_empty());
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some(message))
        );
    });
}

#[gpui::test]
async fn reset_notice_confirms_the_backup_without_exposing_its_name(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let database = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    database
        .execute_batch("CREATE TABLE old_data (value TEXT); PRAGMA user_version = 2147483647;")
        .unwrap();
    drop(database);
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (_shell, window) = mount_shell_with_toasts(test_cx, launch);
    let message = "Previous data saved as backup.";
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |snapshots| {
            snapshots
                .iter()
                .any(|item| item.visible() && item.label() == Some(message))
        },
    )
    .await;
    assert!(root.path().join("hull.sqlite.v2147483647.bak").is_file());
}

#[gpui::test]
async fn compact_settings_uses_collapsible_sidebar_instead_of_wrapping_tabs(
    test_cx: &mut gpui::TestAppContext,
) {
    use gpui::{px, size};
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = mount_shell_with_toasts(test_cx, launch);
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    window.simulate_resize(size(px(600.), px(800.)));
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| shell.open_settings(window, cx));
        window.draw(cx).clear(cx);
    });
    assert!(window.debug_bounds("settings-inline-nav").is_none());
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.toggle_sidebar_from_control(window, cx)
        });
        window.draw(cx).clear(cx);
    });
    let voice = window
        .debug_bounds("settings-nav-Voice")
        .expect("Settings navigation opens in the sidebar");
    window.simulate_click(voice.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            !shell.read(cx).ui.roster.sidebar_overlay,
            "choosing a page closes the compact overlay"
        );
        shell.update(cx, |shell, cx| {
            shell.toggle_sidebar_from_control(window, cx)
        });
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Voice, current page"))
        );
    });
}

#[gpui::test]
fn toast_does_not_move_settings_content(test_cx: &mut gpui::TestAppContext) {
    use crate::toast_stack::{Notice, ToastWindowExt as _};
    use gpui::{px, size};
    use std::time::Duration;

    let clock = test_cx.executor();
    clock.allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = mount_shell_with_toasts(test_cx, launch);
    window.simulate_resize(size(px(1280.), px(800.)));
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| shell.open_settings(window, cx));
        window.draw(cx).clear(cx);
    });
    let sidebar_before = window.debug_bounds("settings-sidebar").unwrap();
    let back_before = window.debug_bounds("settings-back").unwrap();
    window.update(|window, cx| {
        window.push_toast(
            Notice::default()
                .message("Preserved data")
                .with_dismiss("test-dismiss"),
            cx,
        );
        window.draw(cx).clear(cx);
    });
    window.run_until_parked();
    clock.advance_clock(Duration::from_secs(1));
    window.run_until_parked();
    window.update(|window, cx| window.draw(cx).clear(cx));
    let sidebar_after = window.debug_bounds("settings-sidebar").unwrap();
    let back_after = window.debug_bounds("settings-back").unwrap();
    assert_eq!(
        sidebar_before, sidebar_after,
        "toast must not move Settings"
    );
    assert_eq!(back_before, back_after, "toast must not move Back");
    assert!(window.debug_bounds("hull-toast-pill").is_some());
    let shelf = window.debug_bounds("hull-toasts-flow-scroll").unwrap();
    let content = window.update(|window, cx| {
        window
            .root::<gpui_kit::base::Root>()
            .flatten()
            .unwrap()
            .read(cx)
            .content_bounds()
            .unwrap()
    });
    assert!(shelf.top() >= content.top() + px(12.));
    assert_eq!(shelf.center().x, content.center().x);
}

#[gpui::test]
fn durable_toast_is_not_clipped_during_entry(test_cx: &mut gpui::TestAppContext) {
    use crate::toast_stack::{Notice, ToastWindowExt as _};
    use gpui::{px, size};
    use std::time::Duration;

    let clock = test_cx.executor();
    clock.allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (_, window) = mount_shell_with_toasts(test_cx, launch);
    window.simulate_resize(size(px(1280.), px(800.)));
    window.update(|window, cx| {
        window.push_toast(
            Notice::error()
                .message("Model list may be incomplete. Availability is unverified.")
                .action(|_, _| gpui_component::button::Button::new("retry-entry").label("Retry")),
            cx,
        );
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    for delay in [Duration::ZERO, Duration::from_millis(400)] {
        clock.advance_clock(delay);
        window.run_until_parked();
        window.update(|window, cx| window.draw(cx).clear(cx));
        let viewport = window.debug_bounds("hull-toasts-flow-scroll").unwrap();
        let toast = window.debug_bounds("hull-toast-content").unwrap();
        assert!(
            toast.bottom() <= viewport.bottom(),
            "toast {toast:?}, viewport {viewport:?}"
        );
    }
}

#[gpui::test]
fn durable_toasts_are_listed_and_keyboard_reachable(test_cx: &mut gpui::TestAppContext) {
    use crate::toast_stack::{Notice, ToastWindowExt as _};
    use gpui::{px, size};
    use std::time::Duration;

    let clock = test_cx.executor();
    clock.allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = mount_shell_with_toasts(test_cx, launch);
    window.simulate_resize(size(px(800.), px(320.)));
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| shell.open_settings(window, cx));
        for label in ["Dismiss backup", "Dismiss keymap"] {
            window.push_toast(
                Notice::default()
                    .message("Notice")
                    .action(move |_, _| gpui_component::button::Button::new(label).label(label)),
                cx,
            );
        }
        window.draw(cx).clear(cx);
    });
    window.run_until_parked();
    clock.advance_clock(Duration::from_secs(1));
    window.run_until_parked();
    window.update(|window, cx| window.draw(cx).clear(cx));
    let viewport = window.debug_bounds("hull-toasts-flow-scroll").unwrap();
    let bounds = window.update(|window, _| {
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        ["Dismiss backup", "Dismiss keymap"].map(|label| {
            snapshots
                .iter()
                .find(|item| item.label() == Some(label))
                .unwrap()
                .bounds()
        })
    });
    assert!(bounds[0].bottom() <= bounds[1].top());
    assert!(bounds[0].top() >= viewport.top() && bounds[1].bottom() <= viewport.bottom());
    for label in ["Dismiss backup", "Dismiss keymap"] {
        assert!(
            (0..32).any(|_| {
                window.simulate_keystrokes("tab");
                window.update(|window, cx| {
                    window.draw(cx).clear(cx);
                    gpui_kit::base::test_support::snapshots(window)
                        .iter()
                        .any(|item| item.label() == Some(label) && item.focused() == Some(true))
                })
            }),
            "{label} is keyboard reachable"
        );
    }
}

#[gpui::test]
fn persistent_toast_retry_and_dismiss_are_keyboard_reachable(test_cx: &mut gpui::TestAppContext) {
    use crate::toast_stack::{Notice, ToastWindowExt as _};
    use gpui::{px, size};
    use std::time::Duration;

    let clock = test_cx.executor();
    clock.allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = mount_shell_with_toasts(test_cx, launch);
    window.simulate_resize(size(px(800.), px(320.)));
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| shell.open_settings(window, cx));
        window.push_toast(
            Notice::error()
                .message("Could not refresh")
                .action(|_, _| crate::theme::toast_retry("persistent-keyboard-retry"))
                .with_dismiss("persistent-keyboard-dismiss")
                .persistent(),
            cx,
        );
        window.draw(cx).clear(cx);
    });
    clock.advance_clock(Duration::from_secs(1));
    window.run_until_parked();
    for label in ["Retry", "Dismiss"] {
        assert!(
            (0..32).any(|_| {
                window.simulate_keystrokes("tab");
                window.update(|window, cx| {
                    window.draw(cx).clear(cx);
                    gpui_kit::base::test_support::snapshots(window)
                        .iter()
                        .any(|item| item.label() == Some(label) && item.focused() == Some(true))
                })
            }),
            "{label} is keyboard reachable"
        );
    }
}

#[gpui::test]
fn toast_shelf_avoids_current_owner_and_clears_stale_geometry(test_cx: &mut gpui::TestAppContext) {
    use crate::toast_stack::{Notice, ToastLayer, ToastWindowExt as _};
    use gpui::{Context, Render, Window, div, prelude::*, px, size};
    use gpui_kit::base::{ElementExt as _, Root};
    use std::time::Duration;

    struct Probe {
        obstruction: Option<(f32, bool)>,
    }
    impl Render for Probe {
        fn render(
            &mut self,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) -> impl gpui::IntoElement {
            let owner = self.obstruction.map(|(top, above)| {
                div()
                    .debug_selector(|| "toast-probe-owner".to_owned())
                    .absolute()
                    .left(px(375.))
                    .top(px(top))
                    .w(px(250.))
                    .h(px(60.))
                    .on_prepaint(move |bounds, window, cx| {
                        Root::observe_content_obstruction(bounds, above, window, cx);
                    })
            });
            div()
                .relative()
                .size_full()
                .on_prepaint(|bounds, window, cx| {
                    if let Some(root) = window.root::<Root>().flatten() {
                        root.update(cx, |root, cx| {
                            root.set_content_bounds(bounds, cx);
                            root.begin_content_obstruction();
                        });
                    }
                })
                .children(owner)
                .on_prepaint(|_, window, cx| {
                    if let Some(root) = window.root::<Root>().flatten() {
                        root.update(cx, |root, cx| root.finish_content_obstruction(cx));
                    }
                })
                .children(ToastLayer::overlay(window, cx))
        }
    }
    let clock = test_cx.executor();
    clock.allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let mounted = slot.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let probe = cx.new(|_| Probe {
            obstruction: Some((720., false)),
        });
        *mounted.borrow_mut() = Some(probe.clone());
        Root::new(probe, window, cx)
    });
    let probe = slot.borrow().clone().unwrap();
    window.simulate_resize(size(px(1000.), px(800.)));
    window.update(|window, cx| {
        window.push_toast(Notice::default().message("Probe").persistent(), cx);
        window.draw(cx).clear(cx);
    });
    clock.advance_clock(Duration::from_secs(1));
    window.run_until_parked();
    window.update(|window, cx| window.draw(cx).clear(cx));
    let owner = window.debug_bounds("toast-probe-owner").unwrap();
    let shelf = window.debug_bounds("hull-toasts-flow-scroll").unwrap();
    assert!(shelf.bottom() <= owner.top() - px(12.));
    window.update(|window, cx| {
        probe.update(cx, |probe, cx| {
            probe.obstruction = None;
            cx.notify();
        });
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    let shelf = window.debug_bounds("hull-toasts-flow-scroll").unwrap();
    assert_eq!(shelf.top(), px(12.));
    window.update(|window, cx| {
        probe.update(cx, |probe, cx| {
            probe.obstruction = Some((400., true));
            cx.notify();
        });
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    let owner = window.debug_bounds("toast-probe-owner").unwrap();
    let shelf = window.debug_bounds("hull-toasts-flow-scroll").unwrap();
    assert!(shelf.bottom() <= owner.top() - px(12.));
    window.simulate_resize(size(px(640.), px(480.)));
    window.update(|window, cx| {
        probe.update(cx, |probe, cx| {
            probe.obstruction = Some((390., false));
            cx.notify();
        });
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    let owner = window.debug_bounds("toast-probe-owner").unwrap();
    let shelf = window.debug_bounds("hull-toasts-flow-scroll").unwrap();
    assert!(shelf.bottom() + px(12.) <= owner.top());

    window.simulate_resize(size(px(1000.), px(160.)));
    window.update(|window, cx| {
        probe.update(cx, |probe, cx| {
            probe.obstruction = Some((0., true));
            cx.notify();
        });
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    let owner = window.debug_bounds("toast-probe-owner").unwrap();
    let shelf = window.debug_bounds("hull-toasts-flow-scroll").unwrap();
    assert!(shelf.top() >= owner.bottom() + px(12.));
    assert!(shelf.bottom() <= px(160.));
}

#[gpui::test]
fn notices_share_the_top_stack_as_it_resizes(test_cx: &mut gpui::TestAppContext) {
    use crate::toast_stack::{Notice, ToastWindowExt as _};
    use gpui::{px, size};
    use std::time::Duration;

    let clock = test_cx.executor();
    clock.allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (_, window) = mount_shell_with_toasts(test_cx, launch);
    window.simulate_resize(size(px(800.), px(480.)));
    for index in 0..2 {
        window.update(|window, cx| {
            let label = if index == 0 { "Older" } else { "Newest" };
            window.push_toast(Notice::default().message(label), cx);
            if index == 0 {
                window.push_toast(Notice::default().message("Transient"), cx);
            }
            window.draw(cx).clear(cx);
        });
        window.run_until_parked();
        clock.advance_clock(Duration::from_millis(500));
        window.run_until_parked();
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        let viewport = window.debug_bounds("hull-toasts-flow-scroll").unwrap();
        let newest = window.update(|window, _| {
            let label = if index == 0 { "Transient" } else { "Newest" };
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| item.label() == Some(label))
                .expect("newest toast")
                .bounds()
        });
        assert!(
            newest.top() >= viewport.top() && newest.bottom() <= viewport.bottom(),
            "newest toast {newest:?} is outside {viewport:?}"
        );
        window.simulate_resize(size(px(800.), px(320.)));
    }
}

#[gpui::test]
fn compact_learned_notice_stack_remains_scrollable_and_keyboard_reachable(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::toast_stack::{Notice, ToastWindowExt as _};
    use gpui::{px, size};
    use std::time::Duration;

    let clock = test_cx.executor();
    clock.allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = mount_shell_with_toasts(test_cx, launch);
    window.simulate_resize(size(px(760.), px(480.)));
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| shell.open_settings(window, cx));
        window.draw(cx).clear(cx);
    });
    let learned = window.debug_bounds("settings-nav-Learned").unwrap();
    window.simulate_click(learned.center(), Modifiers::default());
    window.update(|window, cx| {
        window.push_toast(
            Notice::default()
                .message("First notice")
                .persistent()
                .action(|_, _| {
                    gpui_component::button::Button::new("compact-shelf-retry")
                        .label("Retry")
                        .on_click(|_, _, _| {})
                }),
            cx,
        );
        for label in ["Second notice", "Third notice", "Fourth notice"] {
            window.push_toast(Notice::default().message(label).persistent(), cx);
        }
        window.push_toast(
            Notice::default()
                .message("Last notice")
                .persistent()
                .with_dismiss("compact-shelf-dismiss"),
            cx,
        );
        window.draw(cx).clear(cx);
    });
    window.run_until_parked();
    clock.advance_clock(Duration::from_secs(1));
    window.run_until_parked();
    window.update(|window, cx| {
        for _ in 0..4 {
            window.draw(cx).clear(cx);
        }
    });
    let (content_region, obstructions, actionable, popups, page_nodes) =
        window.update(|window, cx| {
            let root = window.root::<gpui_kit::base::Root>().flatten().unwrap();
            let root = root.read(cx);
            let page_nodes = gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .filter(|item| item.visible())
                .map(|item| (format!("{item:?}"), item.bounds()))
                .collect::<Vec<_>>();
            (
                root.content_bounds(),
                root.content_obstructions().to_vec(),
                root.actionable_bounds().to_vec(),
                window.popup_obstructions().collect::<Vec<_>>(),
                page_nodes,
            )
        });
    let shelf = window.debug_bounds("hull-toasts-flow-scroll");
    let learning_toggle = window.debug_bounds("profile-learning");
    let settings_viewport = window.debug_bounds("settings-page-scroll").unwrap();
    eprintln!(
        "Learned notice geometry: root={content_region:?} shelf={shelf:?} content={obstructions:?} actionable={actionable:?} popups={popups:?} toggle={learning_toggle:?} page_nodes={page_nodes:?}"
    );
    assert!(
        shelf.is_some(),
        "no Learned shelf: root={content_region:?} content={obstructions:?} actionable={actionable:?} popups={popups:?} page_nodes={page_nodes:?}"
    );
    let shelf = shelf.expect("Learned notice shelf is visible");
    assert!(!obstructions.is_empty(), "Learned content remains measured");
    assert!(
        obstructions
            .iter()
            .all(|(bounds, _)| *bounds != settings_viewport),
        "scroll viewport is not treated as a painted obstruction: {obstructions:?}"
    );
    for (bounds, _) in &obstructions {
        assert!(
            !shelf.intersects(bounds),
            "notice stack overlaps visible Learned content: {shelf:?}, {bounds:?}; all={obstructions:?}"
        );
    }
    let toast_actions = page_nodes
        .iter()
        .filter(|(node, _)| node.contains("Name(\"hull-toasts-flow\")"))
        .map(|(_, bounds)| *bounds)
        .collect::<Vec<_>>();
    for bounds in &actionable {
        if toast_actions
            .iter()
            .any(|toast| toast.contains(&bounds.center()))
        {
            continue;
        }
        assert!(
            !shelf.intersects(bounds),
            "notice stack overlaps a persistent Learned control: {shelf:?}, {bounds:?}; all={actionable:?}"
        );
    }
    for bounds in &popups {
        assert!(
            !shelf.intersects(bounds),
            "Learned notice overlaps popup {bounds:?}: {shelf:?}"
        );
    }
    if let Some(toggle) = learning_toggle {
        assert!(
            !shelf.intersects(&toggle),
            "Learned notice overlaps custom switch: {shelf:?}, {toggle:?}"
        );
    }
    for (node, bounds) in &page_nodes {
        if !node.contains("Name(\"hull-toasts-flow\")") {
            assert!(
                !shelf.intersects(bounds),
                "Learned notice overlaps visible page node {node} at {bounds:?}: {shelf:?}"
            );
        }
    }
    assert!(shelf.size.height > px(48.));
    let before = window.debug_bounds("hull-toast-content").unwrap();
    window.simulate_mouse_move(shelf.center(), None, Modifiers::default());
    window.simulate_event(gpui::ScrollWheelEvent {
        position: shelf.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(100.))),
        ..Default::default()
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    let after = window.debug_bounds("hull-toast-content").unwrap();
    assert!(
        after.top() > before.top(),
        "before {before:?}, after {after:?}"
    );
    window.update(|window, _| {
        let retry = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Retry"))
            .unwrap()
            .bounds();
        assert!(retry.top() >= shelf.top() && retry.bottom() <= shelf.bottom());
    });
    for label in ["Retry", "Dismiss"] {
        let mut reached = false;
        for _ in 0..40 {
            window.simulate_keystrokes("tab");
            reached = window.update(|window, cx| {
                window.draw(cx).clear(cx);
                gpui_kit::base::test_support::snapshots(window)
                    .into_iter()
                    .any(|item| {
                        item.label() == Some(label)
                            && item.focused() == Some(true)
                            && item.bounds().top() >= shelf.top()
                            && item.bounds().bottom() <= shelf.bottom()
                    })
            });
            if reached {
                break;
            }
        }
        assert!(
            reached,
            "{label} must be keyboard reachable inside the shelf"
        );
    }
}

#[gpui::test]
async fn routines_viewport_keeps_notice_clear_of_page_actions(test_cx: &mut gpui::TestAppContext) {
    use crate::toast_stack::{Notice, ToastLayer, ToastWindowExt as _};
    use gpui::{px, size};
    use gpui_kit::base::Root;

    test_cx.executor().allow_parking();
    let scratch = tempfile::tempdir().unwrap();
    let (project, project_root) = seed_scratch_projects(scratch.path(), 1)
        .into_iter()
        .next()
        .unwrap();
    let shell_path = controlled_shell(scratch.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, scratch.path(), &shell_path);
    let (shell, window) = mount_shell_with_toasts(test_cx, launch);
    window.simulate_resize(size(px(760.), px(480.)));
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.create_project_from_root(project_root.clone(), cx)
        });
    });
    window
        .condition(&shell, |shell, _| {
            shell.project_command_task.is_none()
                && shell
                    .runtime_data
                    .as_ref()
                    .is_some_and(|data| data.project() == project)
                && shell.snapshot.project_name.is_some()
        })
        .await;
    window.update(|window, cx| shell.update(cx, |shell, cx| shell.open_routines(window, cx)));
    window
        .condition(&shell, |shell, _| {
            shell.routines_view.is_some() && shell.destination == super::AppDestination::Routines
        })
        .await;
    window.update(|window, cx| {
        window.push_toast(
            Notice::error()
                .message("Couldn’t load routines.")
                .with_dismiss("routines-toast-dismiss")
                .persistent(),
            cx,
        );
        for _ in 0..4 {
            window.draw(cx).clear(cx);
        }
    });
    window.run_until_parked();
    let (shelf, content_region, content, actionable, popups, flow_host, snapshots) =
        window.update(|window, cx| {
            for _ in 0..4 {
                window.draw(cx).clear(cx);
            }
            let root = window.root::<Root>().flatten().unwrap();
            let root = root.read(cx);
            (
                window.toast_shelf_bounds(cx),
                root.content_bounds(),
                root.content_obstructions().to_vec(),
                root.actionable_bounds().to_vec(),
                window.popup_obstructions().collect::<Vec<_>>(),
                ToastLayer::flow_host(window, cx),
                gpui_kit::base::test_support::snapshots(window),
            )
        });
    let routines_view = window.debug_bounds("routines-view");
    eprintln!(
        "Routines notice geometry: root={content_region:?} viewport={routines_view:?} shelf={shelf:?} content={content:?} actionable={actionable:?} popups={popups:?} snapshots={snapshots:?}"
    );
    let shelf = shelf.expect("Routines notice shelf is visible");
    assert!(flow_host, "Routines uses AppShell flow host");
    assert!(!content.is_empty(), "visible Routines content is measured");
    let viewport = routines_view
        .or(content_region)
        .expect("Routines viewport is measured");
    assert!(
        content.iter().all(|(bounds, _)| *bounds != viewport),
        "scroll viewport is not a painted obstruction: viewport={viewport:?}, content={content:?}"
    );
    let back = snapshots
        .iter()
        .find(|item| item.visible() && item.label() == Some("Fixture project 00"))
        .expect("Routines project back action is visible");
    assert_ne!(
        back.disabled(),
        Some(true),
        "project back action is enabled"
    );
    assert!(
        actionable
            .iter()
            .any(|bounds| bounds.contains(&back.bounds().center())),
        "Routines back action is registered: {:?}, actionable={actionable:?}",
        back.bounds()
    );
    let toast_actions = snapshots
        .iter()
        .filter(|item| {
            item.role() == Some(gpui::Role::Button)
                && item
                    .path()
                    .contains(&gpui::ElementId::from("hull-toasts-flow"))
        })
        .map(|item| item.bounds())
        .collect::<Vec<_>>();
    for bounds in &actionable {
        if toast_actions
            .iter()
            .any(|toast| toast.contains(&bounds.center()))
        {
            continue;
        }
        assert!(
            !shelf.intersects(bounds),
            "Routines notice covers page action {bounds:?}: {shelf:?}"
        );
    }
    for bounds in &popups {
        assert!(
            !shelf.intersects(bounds),
            "Routines notice covers popup {bounds:?}: {shelf:?}"
        );
    }
    for item in snapshots.iter().filter(|item| {
        item.visible()
            && item.role().is_some()
            && !item
                .path()
                .contains(&gpui::ElementId::from("hull-toasts-flow"))
    }) {
        assert!(
            !shelf.intersects(&item.bounds()),
            "Routines notice covers page control {item:?}: {shelf:?}"
        );
    }
    for (bounds, _) in &content {
        assert!(
            !shelf.intersects(bounds),
            "Routines notice overlaps visible content {bounds:?}: {shelf:?}"
        );
    }
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "The AppShell popup, transient timer, and recovery actions form one interaction"
)]
async fn flow_popup_pauses_transient_and_reveals_recovery_actions(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::toast_stack::{Notice, ToastLayer, ToastWindowExt as _};
    use gpui::{px, size};
    use gpui_kit::base::test_support::snapshots;
    use std::{cell::Cell, rc::Rc, time::Duration};

    let clock = test_cx.executor();
    clock.allow_parking();
    let scratch = tempfile::tempdir().unwrap();
    seed_scratch_projects(scratch.path(), 12);
    let shell_path = controlled_shell(scratch.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, scratch.path(), &shell_path);
    test_cx.update(|cx| {
        cx.bind_keys(crate::sidebar::switcher_bindings());
        cx.set_global(crate::keymap::KeymapState::default());
    });
    let (shell, window) = mount_shell_with_toasts(test_cx, launch);
    window.simulate_resize(size(px(760.), px(480.)));
    window
        .condition(&shell, |shell, cx| {
            shell.destination_restore_finished && shell.sidebar.read(cx).projects().len() >= 12
        })
        .await;

    window.update(|window, cx| {
        window.push_toast(Notice::default().message("Transient status"), cx);
        for _ in 0..4 {
            window.draw(cx).clear(cx);
        }
        assert!(ToastLayer::flow_host(window, cx));
    });
    let (initial_shelf, initial_content) = window.update(|window, cx| {
        let root = window.root::<gpui_kit::base::Root>().flatten().unwrap();
        (
            window.toast_shelf_bounds(cx).expect("flow shelf bounds"),
            root.read(cx)
                .content_bounds()
                .expect("AppShell content bounds"),
        )
    });
    clock.advance_clock(Duration::from_secs(1));
    window.run_until_parked();

    let trigger = window.update(|window, _| {
        snapshots(window)
            .into_iter()
            .find(|item| {
                item.visible()
                    && item
                        .label()
                        .is_some_and(|label| label.starts_with("Project switcher"))
            })
            .expect("project switcher is available")
            .bounds()
            .center()
    });
    window.simulate_click(trigger, gpui::Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        for _ in 0..3 {
            window.draw(cx).clear(cx);
        }
    });
    let (content, popup_count) = window.update(|window, cx| {
        let root = window.root::<gpui_kit::base::Root>().flatten().unwrap();
        (
            root.read(cx).content_bounds(),
            window.popup_obstructions().count(),
        )
    });
    let popup = window
        .debug_bounds("project-switcher-menu")
        .expect("the project switcher popup is open");
    let content = content.expect("AppShell content is measured");
    eprintln!(
        "Popup-paused toast geometry: content={content:?} initial_content={initial_content:?} popup={popup:?} initial_shelf={initial_shelf:?} popup_count={popup_count}"
    );
    assert_eq!(
        content, initial_content,
        "popup and shelf use the same content bounds"
    );
    assert!(popup_count > 0, "real popup registers an obstruction");
    assert!(
        popup.left() < initial_shelf.right() && popup.right() > initial_shelf.left(),
        "popup crosses the toast lane: popup={popup:?}, shelf={initial_shelf:?}"
    );
    let top_gap = (popup.top() - content.top()).max(px(0.));
    let bottom_gap = (content.bottom() - popup.bottom()).max(px(0.));
    assert!(
        top_gap < px(48.) && bottom_gap < px(48.),
        "popup leaves no 48px toast slot: top_gap={top_gap:?}, bottom_gap={bottom_gap:?}, popup={popup:?}, content={content:?}"
    );

    let retried = Rc::new(Cell::new(false));
    let dismissed = Rc::new(Cell::new(false));
    window.update(|window, cx| {
        let retried = retried.clone();
        let dismissed = dismissed.clone();
        window.push_toast(
            Notice::error()
                .message("Catalog refresh failed")
                .action(move |_, _| {
                    let retried = retried.clone();
                    crate::theme::toast_retry("popup-recovery-retry")
                        .on_click(move |_, _, _| retried.set(true))
                })
                .with_dismiss("popup-recovery-dismiss")
                .on_dismiss(move |_, _| dismissed.set(true))
                .persistent(),
            cx,
        );
    });
    clock.advance_clock(Duration::from_secs(10));
    window.run_until_parked();
    let still_waiting = window.update(|window, cx| window.toasts(cx).len());
    assert_eq!(
        still_waiting, 2,
        "transient timeout pauses while popup blocks every slot"
    );
    assert!(
        window.debug_bounds("hull-toast-pill").is_none(),
        "notices are not painted beneath the blocking popup"
    );

    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        for _ in 0..4 {
            window.draw(cx).clear(cx);
        }
        assert!(window.popup_obstructions().next().is_none());
        assert!(shell.read(cx).sidebar_switcher_focus.is_focused(window));
    });
    let (retry, dismiss) = window.update(|window, _| {
        let items = snapshots(window);
        (
            items
                .iter()
                .find(|item| item.visible() && item.label() == Some("Retry"))
                .expect("Retry is revealed")
                .bounds(),
            items
                .iter()
                .find(|item| item.visible() && item.label() == Some("Dismiss"))
                .expect("Dismiss is revealed")
                .bounds(),
        )
    });
    let shelf = window
        .debug_bounds("hull-toasts-flow-scroll")
        .expect("flow shelf is revealed");
    assert!(shelf.contains(&retry.center()) && shelf.contains(&dismiss.center()));
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    assert!(retried.get(), "revealed Retry action is usable");
    clock.advance_clock(Duration::from_secs(10));
    window.run_until_parked();
    let (remaining, dismiss) = window.update(|window, cx| {
        let items = snapshots(window);
        (
            window.toasts(cx).len(),
            items
                .iter()
                .find(|item| item.visible() && item.label() == Some("Dismiss"))
                .expect("persistent recovery remains after transient expiry")
                .bounds(),
        )
    });
    assert_eq!(remaining, 1, "transient resumes its timeout after reveal");
    window.simulate_click(dismiss.center(), gpui::Modifiers::default());
    clock.advance_clock(Duration::from_secs(1));
    window.run_until_parked();
    let remaining = window.update(|window, cx| window.toasts(cx).len());
    assert_eq!(remaining, 0);
    assert!(dismissed.get(), "revealed Dismiss action is usable");
}

#[gpui::test]
fn toast_shelf_scrolls_in_a_short_window(test_cx: &mut gpui::TestAppContext) {
    use crate::toast_stack::{Notice, ToastWindowExt as _};
    use gpui::{px, size};
    use std::time::Duration;

    let clock = test_cx.executor();
    clock.allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = mount_shell_with_toasts(test_cx, launch);
    window.simulate_resize(size(px(800.), px(320.)));
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| shell.open_settings(window, cx));
        for _ in 0..3 {
            window.push_toast(Notice::default().message("Notice"), cx);
        }
        window.push_toast(
            Notice::default().message("Last notice").action(|_, _| {
                gpui_component::button::Button::new("tall-notice-retry")
                    .label("Retry")
                    .on_click(|_, _, _| {})
            }),
            cx,
        );
        for _ in 0..2 {
            window.push_toast(Notice::default().message("Later notice"), cx);
        }
        window.draw(cx).clear(cx);
    });
    window.run_until_parked();
    clock.advance_clock(Duration::from_secs(6));
    window.run_until_parked();
    window.update(|window, cx| window.draw(cx).clear(cx));
    let viewport = window.debug_bounds("hull-toasts-flow-scroll").unwrap();
    let toast = window.debug_bounds("hull-toast-content").unwrap();
    assert!(viewport.size.height <= px((320. - super::TITLEBAR_HEIGHT) / 2.));
    assert!(toast.size.height <= viewport.size.height);
    let initial_retry = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Retry"))
            .map(|item| item.bounds())
            .unwrap()
    });
    assert!(
        initial_retry.top() < viewport.top() || initial_retry.bottom() > viewport.bottom(),
        "older Retry begins outside the bottom-anchored shelf"
    );
    let mut retry = None;
    for _ in 0..32 {
        window.simulate_keystrokes("tab");
        retry = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| item.label() == Some("Retry") && item.focused() == Some(true))
                .map(|item| item.bounds())
        });
        if retry.is_some() {
            break;
        }
    }
    let retry = retry.expect("Retry receives keyboard focus");
    assert!(
        retry.top() >= viewport.top() && retry.bottom() <= viewport.bottom(),
        "focused Retry is visible in shelf: {retry:?}, {viewport:?}"
    );
    let before = window.debug_bounds("hull-toast-content").unwrap();
    window.simulate_mouse_move(viewport.center(), None, gpui::Modifiers::default());
    window.simulate_event(gpui::ScrollWheelEvent {
        position: viewport.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-200.))),
        ..Default::default()
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    let after = window.debug_bounds("hull-toast-content").unwrap();
    assert!(
        after.top() < before.top(),
        "viewport {viewport:?}, before {before:?}, after {after:?}"
    );
    let retry_after_scroll = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Retry") && item.focused() == Some(true))
            .map(|item| item.bounds())
            .unwrap()
    });
    assert!(retry_after_scroll.top() < viewport.top());
    window.simulate_keystrokes("tab");
    window.update(|window, cx| window.draw(cx).clear(cx));
    let mut retry_again = None;
    for _ in 0..32 {
        window.simulate_keystrokes("tab");
        retry_again = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| item.label() == Some("Retry") && item.focused() == Some(true))
                .map(|item| item.bounds())
        });
        if retry_again.is_some() {
            break;
        }
    }
    let retry_again = retry_again.expect("Retry receives focus again");
    assert!(retry_again.top() >= viewport.top() && retry_again.bottom() <= viewport.bottom());
}

#[gpui::test]
async fn provider_connection_completion_refreshes_open_hull_composer(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = failed_login_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = mount_shell_with_toasts(test_cx, launch);
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    wait_for_connect(window).await;
    let chat = window.update(|_, cx| shell.read(cx).hull_conversation.clone().unwrap());
    window.update(|window, cx| chat.update(cx, |chat, cx| chat.focus_composer(window, cx)));
    window.simulate_input("draft stays here");
    let route_path = hull_runtime::host_provider_routes_path(root.path());
    let route = r#"{"default_route":"local","routes":[{"id":"local","provider_id":"ollama","provider":"chat_completions","preset":"ollama","model":"llama3.2:latest"}]}"#;
    std::fs::write(&route_path, route).unwrap();
    emit_connection_completion(window, &shell);
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        configured_first_run,
    )
    .await;
    std::fs::remove_file(&route_path).unwrap();
    emit_connection_completion(window, &shell);
    wait_for_connect(window).await;
    std::fs::write(&route_path, route).unwrap();
    emit_connection_completion(window, &shell);
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        configured_first_run,
    )
    .await;
}

fn configured_first_run(items: &[gpui_kit::base::test_support::ElementSnapshot]) -> bool {
    items
        .iter()
        .any(|item| item.label() == Some("Send message"))
        && !items
            .iter()
            .any(|item| matches!(item.label(), Some("Connect" | "Connect a provider")))
        && items.iter().any(|item| {
            item.label() == Some("Welcome to Hull") && item.role() == Some(gpui::Role::Heading)
        })
        && !items
            .iter()
            .any(|item| item.label() == Some("Getting started guide"))
        && items.iter().any(|item| {
            item.label()
                .is_some_and(|label| label.starts_with("Model:"))
        })
        && items.iter().any(|item| {
            item.label() == Some("Your AI team starts here.")
                && item.role() == Some(gpui::Role::Label)
        })
        && items.iter().any(|item| {
            item.label() == Some("Message Hull") && item.value() == Some("draft stays here")
        })
}

async fn wait_for_connect(window: &mut gpui::VisualTestContext) {
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| matches!(item.label(), Some("Connect" | "Connect a provider")))
        },
    )
    .await;
}

/// The first-run welcome keeps the composer and provider connection action available.
async fn wait_for_first_run_connect(window: &mut gpui::VisualTestContext) {
    wait_for_connect(window).await;
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items.iter().any(|item| {
                item.label() == Some("Send message unavailable: Connect a provider to start work.")
                    && item.disabled() == Some(true)
            })
        },
    )
    .await;
}

fn emit_connection_completion(
    window: &mut gpui::VisualTestContext,
    shell: &gpui::Entity<AppShell>,
) {
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| shell.open_settings(window, cx));
        let settings = shell.read(cx).settings_view.clone().unwrap();
        settings.update(cx, |_, cx| {
            cx.emit(crate::settings_view::SettingsEvent::ProviderChanged);
            cx.emit(crate::settings_view::SettingsEvent::ReturnToContext);
        });
    });
}

fn click_learning_switch(
    window: &mut gpui::VisualTestContext,
    controls: &[gpui_kit::base::test_support::ElementSnapshot],
) {
    let switch = controls
        .iter()
        .find(|item| item.label() == Some("Learn from answers and overrides"))
        .unwrap()
        .bounds();
    window.simulate_click(switch.center(), Modifiers::default());
}

#[gpui::test]
async fn learned_settings_works_without_a_selected_project(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    window.update(|window, cx| shell.update(cx, |shell, cx| shell.open_user_model(window, cx)));
    let host = window.update(|_, cx| {
        let shell = shell.read(cx);
        assert!(shell.runtime_data.is_none());
        assert_eq!(shell.destination, super::AppDestination::Settings);
        shell.host_runtime_data().unwrap()
    });
    let wait_for_switch = |checked| {
        move |items: &[gpui_kit::base::test_support::ElementSnapshot]| {
            items.iter().any(|item| {
                item.label() == Some("Learn from answers and overrides")
                    && item.checked() == Some(checked)
            })
        }
    };
    eprintln!("learning switch: initial checked");
    let controls = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        wait_for_switch(true),
    )
    .await;
    click_learning_switch(window, &controls);
    eprintln!("learning switch: after first click unchecked");
    let controls = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        wait_for_switch(false),
    )
    .await;
    click_learning_switch(window, &controls);
    eprintln!("learning switch: after second click checked");
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        wait_for_switch(true),
    )
    .await;
    assert!(host.load_user_profile().await.unwrap().learning_enabled);
    assert!(!root.path().join("project-id").exists());
}

#[gpui::test]
async fn settings_controls_name_their_provider_and_their_switch(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    window.update(|window, cx| shell.update(cx, |shell, cx| shell.open_settings(window, cx)));
    // Two providers each have a Connect button; assistive technology must tell them apart.
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            ["Connect OpenAI / ChatGPT", "Connect Anthropic"]
                .iter()
                .all(|name| items.iter().any(|item| item.label() == Some(name)))
        },
    )
    .await;
    window.update(|_, cx| {
        shell
            .read(cx)
            .settings_view
            .clone()
            .unwrap()
            .update(cx, |view, cx| {
                view.select_page(crate::settings_view::SettingsPage::Voice, cx);
            });
    });
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Hold to talk"))
        },
    )
    .await;
}

#[gpui::test]
async fn arrow_keys_move_between_pages_in_the_wide_settings_sidebar(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    window.update(|window, cx| shell.update(cx, |shell, cx| shell.open_user_model(window, cx)));
    let learned_switch = |items: &[gpui_kit::base::test_support::ElementSnapshot]| {
        items
            .iter()
            .any(|item| item.label() == Some("Learn from answers and overrides"))
    };
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        learned_switch,
    )
    .await;
    // Clicking the Learned entry focuses it; Up must reach the sidebar handler and Enter opens Providers.
    let learned = window.debug_bounds("settings-nav-Learned").unwrap();
    window.simulate_click(learned.center(), Modifiers::default());
    window.simulate_keystrokes("up enter");
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| !learned_switch(items),
    )
    .await;
}

#[gpui::test]
async fn global_inbox_opens_without_a_selected_project(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let route = r#"{"default_route":"local","routes":[{"id":"local","provider_id":"ollama","provider":"chat_completions","preset":"ollama","model":"llama3.2:latest"}]}"#;
    std::fs::write(hull_runtime::host_provider_routes_path(root.path()), route).unwrap();
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    window.update(|window, cx| shell.update(cx, |shell, cx| shell.enter_inbox(window, cx)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            shell.read(cx).inbox.is_some(),
            "global Inbox must initialize from the host"
        );
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Connect a provider")),
            "Inbox must not show a provider recovery action"
        );
    });
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Seeds and reopens a real host before answering from the mounted global Inbox."
)]
async fn global_inbox_loads_questions_without_selecting_a_project(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::runtime_data::test_support;
    test_cx.executor().allow_parking();
    let (root, runtime, executor, data) = test_support::routed_question_runtime_fixture();
    let decision = test_support::ask_routed_question(&data).answer.decision;
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
    drop(data);
    drop(runtime);
    drop(executor);
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let mounted = slot.clone();
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let shell = cx.new(|cx| AppShell::new(window, cx, launch));
        *mounted.borrow_mut() = Some(shell.clone());
        gpui_kit::base::Root::new(shell, window, cx)
    });
    let shell = slot.borrow().clone().expect("mounted shell");
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    window.update(|window, cx| shell.update(cx, |shell, cx| shell.enter_inbox(window, cx)));
    let inbox = window.update(|_, cx| {
        let shell = shell.read(cx);
        assert!(
            shell.runtime_data.is_none(),
            "no project should be selected"
        );
        shell.inbox.clone().expect("global Inbox from host")
    });
    window
        .condition(&inbox, |inbox, _| {
            crate::decisions_view::tests::has_row(inbox, decision)
        })
        .await;
    window
        .condition(&shell, |shell, cx| {
            shell.workspace_inbox_count.read(cx).state
                == crate::decisions::InboxCountState::Ready(1)
        })
        .await;
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(900.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    let editor = window
        .debug_bounds("inbox-answer-editor")
        .expect("answer editor visible");
    window.simulate_click(editor.center(), gpui::Modifiers::default());
    window.simulate_input("Keep");
    let answer = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Answer"))
            .expect("Answer button")
            .bounds()
    });
    window.simulate_click(answer.center(), gpui::Modifiers::default());
    window
        .condition(&inbox, |inbox, _| {
            !crate::decisions_view::tests::has_row(inbox, decision)
        })
        .await;
    window
        .condition(&shell, |shell, cx| {
            shell.workspace_inbox_count.read(cx).state
                == crate::decisions::InboxCountState::Ready(0)
        })
        .await;
}

#[gpui::test]
async fn first_run_welcome_keeps_draft_and_provider_recovery_available(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, cx| {
            shell.destination_restore_finished
                && shell.sidebar.read(cx).has_no_projects()
                && shell.hull_conversation.is_some()
        })
        .await;
    let chat = window.update(|_, cx| shell.read(cx).hull_conversation.clone().unwrap());
    window
        .condition(&chat, |chat, cx| chat.showing_open_folder(cx))
        .await;
    wait_for_first_run_connect(window).await;
    window.update(|window, cx| chat.update(cx, |chat, cx| chat.focus_composer(window, cx)));
    window.simulate_input("Keep this draft");
    let connect = assert_first_run_welcome(window);
    window.simulate_click(connect.center(), Modifiers::default());
    window
        .condition(&shell, |shell, _| {
            shell.destination == super::AppDestination::Settings
        })
        .await;
    return_to_hull_chat(window, &shell, &chat).await;
    window.update(|_, cx| {
        assert_eq!(
            shell
                .read(cx)
                .hull_conversation
                .as_ref()
                .unwrap()
                .entity_id(),
            chat.entity_id()
        );
    });
    assert_first_run_welcome(window);
}

fn assert_first_run_welcome(window: &mut gpui::VisualTestContext) -> gpui::Bounds<gpui::Pixels> {
    window.update(|window, cx| window.draw(cx).clear(cx));
    let composer = window.debug_bounds("composer-surface").unwrap();
    assert_eq!(composer.size.height, gpui::px(122.));
    window.update(|window, _| {
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(snapshots.iter().any(|item| {
            item.label() == Some("Welcome to Hull") && item.role() == Some(gpui::Role::Heading)
        }));
        assert!(snapshots.iter().any(|item| {
            item.label() == Some("Your AI team starts here.")
                && item.role() == Some(gpui::Role::Label)
        }));
        assert!(
            !snapshots
                .iter()
                .any(|item| { matches!(item.label(), Some("Getting started guide" | "Not now")) })
        );
        assert!(snapshots.iter().any(|item| {
            item.label()
                .is_some_and(|label| label.starts_with("Dictate"))
        }));
        assert!(snapshots.iter().any(|item| {
            item.label() == Some("Send message unavailable: Connect a provider to start work.")
                && item.disabled() == Some(true)
        }));
        assert!(!snapshots.iter().any(|item| {
            item.label()
                .is_some_and(|label| label.starts_with("Model:"))
        }));
        assert!(
            snapshots
                .iter()
                .any(|item| item.label() == Some("Open folder"))
        );
        assert!(snapshots.iter().any(|item| {
            item.label() == Some("Message Hull") && item.value() == Some("Keep this draft")
        }));
        snapshots
            .iter()
            .find(|item| matches!(item.label(), Some("Connect" | "Connect a provider")))
            .expect("provider recovery remains available on first run")
            .bounds()
    })
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "The shared compact shelf must preserve both first-run actions and a growing draft across notice changes."
)]
async fn compact_first_run_keeps_actions_stable_when_notice_appears_and_dismisses(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::toast_stack::{Notice, ToastWindowExt as _};
    use gpui::{px, size};

    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = mount_shell_with_toasts(test_cx, launch);
    window.simulate_resize(size(px(760.), px(480.)));
    window
        .condition(&shell, |shell, cx| {
            shell.destination_restore_finished
                && shell.sidebar.read(cx).has_no_projects()
                && shell.hull_conversation.is_some()
        })
        .await;
    let chat = window.update(|_, cx| shell.read(cx).hull_conversation.clone().unwrap());
    window
        .condition(&chat, |chat, cx| chat.showing_open_folder(cx))
        .await;
    wait_for_first_run_connect(window).await;
    window.update(|window, cx| {
        chat.update(cx, |chat, cx| chat.focus_composer(window, cx));
        for _ in 0..3 {
            window.draw(cx).clear(cx);
        }
    });
    let before = window.debug_bounds("hull-welcome-scroll").unwrap();
    let composer = window.debug_bounds("composer-surface").unwrap();
    let title = window.debug_bounds("hull-welcome-title").unwrap();
    let buttons = window.update(|window, _| {
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        ["Connect", "Open folder"].map(|label| {
            snapshots
                .iter()
                .find(|item| {
                    item.label() == Some(label)
                        || (label == "Connect" && item.label() == Some("Connect a provider"))
                })
                .unwrap()
                .bounds()
        })
    });
    assert_eq!(composer.size.height, px(122.));
    assert!(
        buttons
            .iter()
            .all(|bounds| bounds.bottom() <= before.bottom())
    );
    window.update(|window, cx| {
        window.push_toast(
            Notice::default()
                .message("Notice")
                .persistent()
                .with_dismiss("welcome-compact-dismiss"),
            cx,
        );
        for _ in 0..3 {
            window.draw(cx).clear(cx);
        }
    });
    let reserved_viewport = window.debug_bounds("hull-welcome-scroll").unwrap();
    let reserved_composer = window.debug_bounds("composer-surface").unwrap();
    let reserved_title = window.debug_bounds("hull-welcome-title").unwrap();
    assert!(reserved_viewport.top() > before.top());
    assert!(reserved_viewport.size.height < before.size.height);
    assert_eq!(reserved_composer.size, composer.size);
    assert_eq!(reserved_title.size, title.size);
    let shelf = window.debug_bounds("hull-toasts-flow-scroll").unwrap();
    assert!(
        shelf.bottom() + px(12.) <= reserved_viewport.top(),
        "compact notice must precede the reserved Welcome viewport {reserved_viewport:?}: {shelf:?}"
    );
    let visible_content = window.update(|window, cx| {
        window
            .root::<gpui_kit::base::Root>()
            .flatten()
            .unwrap()
            .read(cx)
            .content_obstructions()
            .to_vec()
    });
    assert!(
        !visible_content.is_empty(),
        "Welcome content remains measured"
    );
    for (bounds, _) in visible_content {
        assert!(
            shelf.bottom() + px(12.) <= bounds.top() || bounds.bottom() + px(12.) <= shelf.top(),
            "notice overlaps visible Welcome content: {shelf:?}, {bounds:?}"
        );
    }
    window.update(|window, _| {
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| {
                    item.label() == Some("Message Hull") && item.focused() == Some(true)
                })
        );
    });
    let dismiss = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Dismiss"))
            .unwrap()
            .bounds()
    });
    window.simulate_click(dismiss.center(), Modifiers::default());
    window.update(|window, cx| {
        for _ in 0..3 {
            window.draw(cx).clear(cx);
        }
    });
    assert_eq!(
        window.debug_bounds("composer-surface").unwrap().size.height,
        composer.size.height
    );
    assert_eq!(
        window.debug_bounds("hull-welcome-title").unwrap().size,
        title.size
    );
    window.update(|window, cx| {
        chat.update(cx, |chat, cx| {
            chat.set_open_folder_prompt(false, Some(1), cx);
            chat.focus_composer(window, cx);
        });
    });
    window.simulate_input("one\ntwo\nthree\nfour\nfive\nsix\nseven");
    window.update(|window, cx| {
        for _ in 0..3 {
            window.draw(cx).clear(cx);
        }
    });
    let grown = window.debug_bounds("composer-surface").unwrap();
    assert!(
        grown.size.height > px(122.),
        "the connected draft grows naturally"
    );
    window.simulate_resize(size(px(760.), px(360.)));
    window.update(|window, cx| {
        for _ in 0..3 {
            window.draw(cx).clear(cx);
        }
    });
    let viewport = window.debug_bounds("hull-welcome-scroll").unwrap();
    let before_scroll = window.debug_bounds("hull-welcome-title").unwrap();
    window.simulate_event(gpui::ScrollWheelEvent {
        position: gpui::point(viewport.left() + px(4.), viewport.center().y),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-120.))),
        ..Default::default()
    });
    window.update(|window, cx| {
        for _ in 0..3 {
            window.draw(cx).clear(cx);
        }
    });
    let title = window.debug_bounds("hull-welcome-title").unwrap();
    assert!(
        title.top() < before_scroll.top(),
        "long content must scroll manually"
    );
    let grown = window.debug_bounds("composer-surface").unwrap();
    window.update(|window, cx| {
        window.push_toast(
            Notice::default()
                .message("Another notice")
                .persistent()
                .with_dismiss("welcome-draft-dismiss"),
            cx,
        );
        for _ in 0..3 {
            window.draw(cx).clear(cx);
        }
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| {
                    item.label() == Some("Message Hull")
                        && item.focused() == Some(true)
                        && item.value() == Some("one\ntwo\nthree\nfour\nfive\nsix\nseven")
                })
        );
    });
    let reserved_viewport = window.debug_bounds("hull-welcome-scroll").unwrap();
    assert_eq!(
        window.debug_bounds("composer-surface").unwrap().size,
        grown.size
    );
    assert_eq!(
        window.debug_bounds("hull-welcome-title").unwrap().size,
        title.size
    );
    let shelf = window.debug_bounds("hull-toasts-flow-scroll").unwrap();
    assert!(
        shelf.bottom() + px(12.) <= reserved_viewport.top(),
        "notice clears the reserved Welcome viewport: {shelf:?}, {reserved_viewport:?}"
    );
}

#[gpui::test]
async fn first_run_welcome_shows_provider_refresh_as_busy(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = mount_shell_with_toasts(test_cx, launch);
    window
        .condition(&shell, |shell, cx| {
            shell.destination_restore_finished
                && shell.sidebar.read(cx).has_no_projects()
                && shell.hull_conversation.is_some()
        })
        .await;
    let chat = window.update(|_, cx| shell.read(cx).hull_conversation.clone().unwrap());
    window
        .condition(&chat, |chat, cx| chat.showing_open_folder(cx))
        .await;
    wait_for_first_run_connect(window).await;
    std::fs::write(
        hull_runtime::host_provider_routes_path(root.path()),
        r#"{"default_route":"local","routes":[{"id":"local","provider_id":"local","provider":"chat_completions","endpoint":"http://127.0.0.1:9/v1","model":"fixture"}]}"#,
    ).unwrap();
    window.update(|window, cx| {
        chat.update(cx, |chat, cx| chat.provider_settings_changed(cx));
        window.draw(cx).clear(cx);
    });
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots
                .iter()
                .any(|item| item.label() == Some("Refreshing provider settings")
                    && item.role() == Some(gpui::Role::Button)
                    && item.disabled() == Some(true))
        );
        assert!(
            !snapshots
                .iter()
                .any(|item| item.label() == Some("Connect a provider")
                    && item.role() == Some(gpui::Role::Button))
        );
        assert!(!snapshots.iter().any(|item| {
            item.label()
                .is_some_and(|label| label.starts_with("Model:"))
        }));
    });
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Welcome to Hull"))
                && !items
                    .iter()
                    .any(|item| item.label() == Some("Refreshing provider settings"))
        },
    )
    .await;
}

struct FolderTestPhase(&'static str);

impl Drop for FolderTestPhase {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("first-folder test phase: {}", self.0);
        }
    }
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises first-folder recovery, provider navigation, and composer focus end to end."
)]
async fn first_folder_picker_keeps_hull_chat_open(test_cx: &mut gpui::TestAppContext) {
    let mut phase = FolderTestPhase("startup");
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("first-project");
    std::fs::create_dir(&folder).unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .real_condition(&shell, "first-folder chat startup", |shell, cx| {
            shell.destination_restore_finished
                && shell.sidebar.read(cx).has_no_projects()
                && shell.hull_conversation.is_some()
        })
        .await;
    let chat = window.update(|_, cx| shell.read(cx).hull_conversation.clone().unwrap());
    window
        .real_condition(&chat, "first-folder open state", |chat, cx| {
            chat.showing_open_folder(cx)
        })
        .await;
    phase.0 = "provider controls";
    verify_provider_controls(window, &shell, &chat).await;
    phase.0 = "cancel folder picker";
    focus_folder_with_tab(window);
    window.simulate_keystrokes("enter");
    assert!(window.did_prompt_for_paths());
    window.simulate_path_prompt_response(|_| None);
    window
        .real_condition(&shell, "folder picker cancellation", |shell, _| {
            shell.project_picker_task.is_none()
        })
        .await;
    assert_composer_focused(window, "focus returns to Hull composer after cancelling");
    phase.0 = "open folder picker";
    focus_folder_with_tab(window);
    window.simulate_keystrokes("enter");
    assert!(window.did_prompt_for_paths());
    window.simulate_path_prompt_response(move |options| {
        assert!(options.directories && !options.files);
        Some(vec![folder])
    });
    window
        .real_condition(&shell, "folder picker completion", |shell, _| {
            shell.project_picker_task.is_none()
        })
        .await;
    assert_composer_focused(
        window,
        "focus returns to Hull composer after the picker closes",
    );
    phase.0 = "project completion";
    window
        .real_condition(&shell, "first-folder project completion", |shell, cx| {
            !shell.sidebar.read(cx).projects().is_empty() && shell.project_command_task.is_none()
        })
        .await;
    assert_first_project_in_hull(window, &shell);
    window
        .real_condition(&chat, "first-folder project chat state", |chat, cx| {
            !chat.showing_open_folder(cx)
        })
        .await;
}

#[gpui::test]
async fn adding_an_open_folder_selects_it_and_shows_a_notice(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("existing-project");
    std::fs::create_dir(&folder).unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, cx| {
            shell.destination_restore_finished
                && shell.sidebar.read(cx).has_no_projects()
                && shell.hull_conversation.is_some()
        })
        .await;
    let data = window.update(|_, cx| shell.read(cx).host_runtime_data().unwrap());
    let existing_project = hull_core::ProjectId::new();
    let project_root = folder.clone();
    assert_eq!(
        data.submit_project_command(move |runtime| async move {
            runtime
                .create_project(
                    existing_project,
                    "Existing project".to_owned(),
                    project_root,
                )
                .await
        })
        .await
        .unwrap(),
        hull_core::ProjectCreationOutcome::Created(existing_project)
    );
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.create_project_from_root(folder.clone(), cx)
        });
    });
    window
        .condition(&shell, |shell, _| {
            shell.project_command_task.is_none()
                && shell.destination == super::AppDestination::HullConversation
                && shell
                    .runtime_data
                    .as_ref()
                    .is_some_and(|data| data.project() == existing_project)
                && shell
                    .portable_import_notice
                    .as_ref()
                    .is_some_and(|notice| notice.message == "This folder is already open.")
        })
        .await;
}

fn assert_first_project_in_hull(
    window: &mut gpui::VisualTestContext,
    shell: &gpui::Entity<AppShell>,
) {
    window.update(|_, cx| {
        let shell = shell.read(cx);
        assert_eq!(shell.destination, super::AppDestination::HullConversation);
        assert_eq!(shell.sidebar.read(cx).projects().len(), 1);
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            !snapshots
                .iter()
                .any(|item| { matches!(item.label(), Some("Not now" | "Getting started guide")) })
        );
        assert!(snapshots.iter().any(|item| {
            item.label()
                .is_some_and(|label| label.starts_with("Model:"))
        }));
    });
}

async fn verify_provider_controls(
    window: &mut gpui::VisualTestContext,
    shell: &gpui::Entity<AppShell>,
    chat: &gpui::Entity<crate::seat_view::SeatView>,
) {
    let mut phase = FolderTestPhase("provider target");
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| matches!(item.label(), Some("Connect" | "Connect a provider")))
        },
    )
    .await;
    let provider_button = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots
                .iter()
                .any(|s| matches!(s.label(), Some("Connect" | "Connect a provider"))),
            "provider recovery offers one Connect action beside Open folder"
        );
        assert!(
            snapshots
                .iter()
                .any(|s| s.label().is_some_and(|label| label == "Open folder")),
            "Open folder action in Hull chat"
        );
        snapshots
            .iter()
            .find(|s| matches!(s.label(), Some("Connect" | "Connect a provider")))
            .expect("Connect action")
            .bounds()
    });
    phase.0 = "provider pointer activation";
    window.simulate_click(provider_button.center(), Modifiers::default());
    window
        .real_condition(shell, "provider pointer activation", |shell, _| {
            shell.destination == super::AppDestination::Settings
        })
        .await;
    phase.0 = "provider keyboard activation";
    return_to_hull_chat(window, shell, chat).await;
    verify_provider_keyboard(window, shell, chat).await;
}

fn focus_folder_with_tab(window: &mut gpui::VisualTestContext) {
    for _ in 0..8 {
        window.simulate_keystrokes("tab");
        let focused = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Open folder") && item.focused() == Some(true))
        });
        if focused {
            return;
        }
    }
    panic!("Open folder action is reachable by keyboard");
}

async fn verify_provider_keyboard(
    window: &mut gpui::VisualTestContext,
    shell: &gpui::Entity<AppShell>,
    chat: &gpui::Entity<crate::seat_view::SeatView>,
) {
    window.update(|window, cx| chat.update(cx, |chat, cx| chat.focus_composer(window, cx)));
    focus_folder_with_tab(window);
    window.update(|window, cx| chat.update(cx, |chat, cx| chat.focus_composer(window, cx)));
    let mut provider_focused = false;
    for _ in 0..8 {
        window.simulate_keystrokes("tab");
        provider_focused = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| {
                    matches!(item.label(), Some("Connect" | "Connect a provider"))
                        && item.focused() == Some(true)
                })
        });
        if provider_focused {
            break;
        }
    }
    assert!(provider_focused, "Connect action is reachable by keyboard");
    window.simulate_keystrokes("enter");
    window.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    window
        .real_condition(shell, "provider keyboard activation", |shell, _| {
            shell.destination == super::AppDestination::Settings
        })
        .await;
    return_to_hull_chat(window, shell, chat).await;
}

async fn return_to_hull_chat(
    window: &mut gpui::VisualTestContext,
    shell: &gpui::Entity<AppShell>,
    chat: &gpui::Entity<crate::seat_view::SeatView>,
) {
    window.update(|window, cx| {
        let returned = shell.update(cx, |shell, cx| shell.return_from_settings(window, cx));
        assert!(
            returned,
            "Settings should retain the Hull chat return destination"
        );
    });
    window
        .real_condition(shell, "return to Hull conversation", |shell, _| {
            shell.destination == super::AppDestination::HullConversation
        })
        .await;
    window.update(|window, cx| chat.update(cx, |chat, cx| chat.focus_composer(window, cx)));
}

fn assert_composer_focused(window: &mut gpui::VisualTestContext, message: &str) {
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let focused = gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|snapshot| {
                snapshot
                    .label()
                    .is_some_and(|label| label == "Message Hull")
            })
            .and_then(|snapshot| snapshot.focused());
        assert_eq!(focused, Some(true), "{message}");
    });
}

pub(super) fn scratch_launch(root: &Path, shell: &Path) -> crate::launch::AppLaunch {
    crate::launch::AppLaunch {
        data_dir: Some(root.to_owned()),
        shell_path: Some(shell.to_owned()),
        inherited_shell_environment: vec![
            ("HOME".into(), root.as_os_str().to_owned()),
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("SHELL".into(), "/bin/sh".into()),
        ],
    }
}

async fn wait_for_provider_notice_rendered(
    window: &mut gpui::VisualTestContext,
    shell: &gpui::Entity<AppShell>,
) -> Vec<gpui_kit::base::test_support::ElementSnapshot> {
    crate::notification_test_support::wait_for_view(
        window,
        shell,
        std::time::Duration::from_secs(5),
        |shell, _| {
            shell.hull_conversation.is_some()
                && shell.runtime_bootstrap_task.is_none()
                && shell.runtime_startup_error.is_none()
                && shell.runtime_host.as_ref().is_some_and(|host| {
                    matches!(
                        host.data().provider_recovery_status(),
                        hull_runtime::ProviderRecoveryStatus::Unavailable {
                            reason: hull_runtime::PROVIDER_CHECK_FAILED_MESSAGE
                        }
                    )
                })
        },
    )
    .await;
    // #3151 attempt 1: the old host-ready predicate passed before the notice rendered.
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |snapshots| {
            snapshots.iter().any(|snapshot| {
                snapshot.visible()
                    && snapshot
                        .label()
                        .is_some_and(|label| label == "Couldn’t check providers.")
            })
        },
    )
    .await
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises failed and successful rechecks with the same unsent draft."
)]
async fn invalid_provider_routes_keep_hull_chat_available_and_report_unavailable_settings(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let route_path = root.path().join("provider-routes.json");
    std::fs::write(&route_path, b"{").unwrap();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::load_from_path(
            root.path().join("keymap.json"),
        ));
    });
    let launch = scratch_launch(root.path(), &shell_path);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let mounted = slot.clone();
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let shell = cx.new(|cx| AppShell::new(window, cx, launch));
        *mounted.borrow_mut() = Some(shell.clone());
        gpui_kit::base::Root::new(shell, window, cx)
    });
    let view = slot.borrow().clone().expect("mounted shell");
    let snapshots = wait_for_provider_notice_rendered(window, &view).await;
    assert!(
        snapshots.iter().any(|snapshot| {
            snapshot.visible()
                && snapshot
                    .label()
                    .is_some_and(|label| label == "Couldn’t check providers.")
        }),
        "Hull chat visibly reports that provider settings are unavailable"
    );
    assert!(snapshots.iter().any(|item| {
        item.label() == Some("Welcome to Hull") && item.role() == Some(gpui::Role::Heading)
    }));
    assert!(
        !snapshots
            .iter()
            .any(|item| item.label() == Some("Getting started guide"))
    );
    assert!(
        snapshots
            .iter()
            .any(|item| item.label() == Some("Message Hull"))
    );
    assert!(
        !snapshots
            .iter()
            .any(|item| item.label() == Some("Connect a provider")
                && item.role() == Some(gpui::Role::Button))
    );
    let chat = window.update(|_, cx| view.read(cx).hull_conversation.clone().unwrap());
    window.update(|window, cx| chat.update(cx, |chat, cx| chat.focus_composer(window, cx)));
    window.simulate_input("Keep this provider-check draft");
    for _ in 0..2 {
        let retry = wait_for_provider_notice_rendered(window, &view)
            .await
            .into_iter()
            .find(|item| {
                item.label() == Some("Try again") && item.role() == Some(gpui::Role::Button)
            })
            .expect("provider recheck button");
        window.simulate_click(retry.bounds().center(), gpui::Modifiers::default());
        crate::notification_test_support::wait_for_rendered_view(
            window,
            std::time::Duration::from_secs(5),
            |items| {
                items.iter().any(|item| {
                    item.label() == Some("Try again")
                        && item.role() == Some(gpui::Role::Button)
                        && item.disabled() != Some(true)
                })
            },
        )
        .await;
    }
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(items.iter().any(|item| item.label() == Some("Message Hull")
            && item.value() == Some("Keep this provider-check draft")));
    });
    window.update(|window, cx| {
        view.update(cx, |view, cx| view.open_settings(window, cx));
        assert!(view.read(cx).settings_view.is_some());
    });
    let data = window.update(|_, cx| {
        view.read(cx)
            .runtime_host
            .as_ref()
            .expect("host is available")
            .data()
    });
    assert!(matches!(
        data.provider_recovery_status(),
        hull_runtime::ProviderRecoveryStatus::Unavailable {
            reason: hull_runtime::PROVIDER_CHECK_FAILED_MESSAGE
        }
    ));
    assert_eq!(std::fs::read(&route_path).unwrap(), b"{");
    window.update(|window, cx| {
        view.update(cx, |shell, cx| shell.open_hull_conversation(window, cx));
    });
    let retry = wait_for_provider_notice_rendered(window, &view)
        .await
        .into_iter()
        .find(|item| item.label() == Some("Try again") && item.role() == Some(gpui::Role::Button))
        .expect("Retry is still available after returning from Settings");
    std::fs::write(&route_path, r#"{"default_route":"local","routes":[{"id":"local","provider_id":"ollama","provider":"chat_completions","preset":"ollama","model":"llama3.2:latest"}]}"#).unwrap();
    window.simulate_click(retry.bounds().center(), gpui::Modifiers::default());
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Send message") && item.disabled() != Some(true))
                && items.iter().any(|item| {
                    item.label() == Some("Message Hull")
                        && item.value() == Some("Keep this provider-check draft")
                })
                && items
                    .iter()
                    .any(|item| item.label() == Some("Welcome to Hull"))
                && !items
                    .iter()
                    .any(|item| item.label() == Some("Couldn’t check providers."))
        },
    )
    .await;
}

#[gpui::test]
async fn pending_bootstrap_shows_starting_until_hull_chat_is_ready(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let (root, gate, shell) = gated_startup();
    let (view, window) = open_pending_startup(test_cx, root.path(), &shell);
    window.update(|window, cx| {
        assert!(view.read(cx).runtime_bootstrap_task.is_some());
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let starting = snapshots
            .iter()
            .find(|item| item.label() == Some("Starting Hull"))
            .unwrap();
        assert_eq!(starting.role(), Some(gpui::Role::Status));
        assert!(
            snapshots
                .iter()
                .any(|item| item.label() == Some("Welcome to Hull"))
        );
        assert!(
            snapshots.iter().any(|item| {
                item.label() == Some("Open folder") && item.disabled() == Some(true)
            })
        );
        assert!(
            !snapshots
                .iter()
                .any(|item| item.label() == Some("Send message"))
        );
    });
    let release = std::thread::spawn(move || std::fs::write(gate, b"continue\n"));
    window
        .condition(&view, |view, _| {
            view.hull_conversation.is_some() && view.runtime_bootstrap_task.is_none()
        })
        .await;
    release.join().unwrap().unwrap();
    window.run_until_parked();
    window.update(|window, _| {
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots
                .iter()
                .any(|item| item.label() == Some("Message Hull"))
        );
    });
}

fn gated_startup() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let gate = root.path().join("startup-gate");
    assert!(
        std::process::Command::new("/usr/bin/mkfifo")
            .arg(&gate)
            .status()
            .unwrap()
            .success()
    );
    let shell = controlled_shell(
        root.path(),
        "read -r release < \"$HOME/startup-gate\"; exec /bin/sh -c \"$3\"",
    );
    (root, gate, shell)
}

fn open_pending_startup(
    test_cx: &mut gpui::TestAppContext,
    root: &Path,
    shell: &Path,
) -> (gpui::Entity<AppShell>, &'static mut gpui::VisualTestContext) {
    use std::ops::Deref as _;
    let launch = initialized_scratch_launch(test_cx, root, shell);
    let mut view = None;
    // Keep the FIFO-gated bootstrap pending; add_window_view drains the executor.
    let handle = test_cx.update(|cx| {
        cx.open_window(gpui::WindowOptions::default(), |window, cx| {
            let shell = cx.new(|cx| AppShell::new(window, cx, launch));
            view = Some(shell.clone());
            cx.new(|cx| gpui_kit::base::Root::new(shell, window, cx))
        })
        .unwrap()
    });
    let window = gpui::VisualTestContext::from_window(*handle.deref(), test_cx).into_mut();
    (view.expect("mounted shell"), window)
}

fn competing_host() -> (tempfile::TempDir, crate::runtime_data::RuntimeHost) {
    let other = tempfile::tempdir().unwrap();
    let other_shell = controlled_shell(other.path(), "exec /bin/sh -c \"$3\"");
    let other_launch = scratch_launch(other.path(), &other_shell);
    let host = crate::runtime_data::RuntimeHost::start_at(
        other.path().to_owned(),
        other_shell,
        other_launch.inherited_shell_environment,
        tokio_util::sync::CancellationToken::new(),
    )
    .unwrap();
    (other, host)
}

#[gpui::test]
async fn competing_host_startup_error_replaces_pending_view(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    let (_other, other_host) = competing_host();
    let (root, gate, shell) = gated_startup();
    let (view, window) = open_pending_startup(test_cx, root.path(), &shell);
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Starting Hull"))
        );
        cx.set_global(super::RuntimeHostGlobal(std::sync::Arc::new(other_host)));
    });
    let release = std::thread::spawn(move || std::fs::write(gate, b"continue\n"));
    window
        .condition(&view, |view, _| {
            view.runtime_startup_error.is_some() && view.runtime_bootstrap_task.is_none()
        })
        .await;
    release.join().unwrap().unwrap();
    let snapshots = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Couldn’t start agents."))
        },
    )
    .await;
    {
        assert!(snapshots.iter().any(|item| item.label() == Some("Retry")));
        assert!(
            !snapshots
                .iter()
                .any(|item| item.label() == Some("Starting Hull"))
        );
    }
}

#[gpui::test]
async fn startup_retry_keeps_visible_focus_when_host_mismatch_is_immediate(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let (_other, other_host) = competing_host();
    let root = tempfile::tempdir().unwrap();
    let shell = controlled_shell(root.path(), "exit 7");
    let launch = failed_login_launch(test_cx, root.path(), &shell);
    let (view, window) = mount_shell_with_toasts(test_cx, launch);
    window
        .condition(&view, |view, _| {
            view.runtime_startup_error.is_some() && view.runtime_bootstrap_task.is_none()
        })
        .await;
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| items.iter().any(|item| item.label() == Some("Retry")),
    )
    .await;
    assert!((0..32).any(|_| {
        window.simulate_keystrokes("tab");
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Retry") && item.focused() == Some(true))
        })
    }));
    let failure = window.update(|_, cx| {
        cx.set_global(super::RuntimeHostGlobal(std::sync::Arc::new(other_host)));
        view.read(cx).runtime_startup_error.clone().unwrap()
    });
    window.simulate_keystrokes("enter");
    window.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    window.run_until_parked();
    window.update(|_, cx| {
        let shell = view.read(cx);
        assert!(
            shell
                .runtime_startup_error
                .as_ref()
                .is_some_and(|current| !std::rc::Rc::ptr_eq(current, &failure)),
            "Retry must publish the immediate host mismatch"
        );
        assert!(shell.runtime_bootstrap_task.is_none());
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            view.read(cx).sidebar_toggle_focus.is_focused(window),
            "Retry must return focus to the sidebar toggle after immediate failure"
        );
    });
    let bounds = window
        .debug_bounds("sidebar-toggle")
        .expect("visible sidebar toggle");
    assert!(bounds.size.width > gpui::px(0.) && bounds.size.height > gpui::px(0.));
}

#[gpui::test]
async fn competing_host_startup_error_releases_settings_retry(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    let (_other, other_host) = competing_host();
    let (root, gate, shell) = gated_startup();
    let (view, window) = open_pending_startup(test_cx, root.path(), &shell);
    window.update(|window, cx| {
        view.update(cx, |view, cx| view.open_settings(window, cx));
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots
                .iter()
                .any(|item| item.label() == Some("Connecting…") && item.disabled() == Some(true))
        );
        cx.set_global(super::RuntimeHostGlobal(std::sync::Arc::new(other_host)));
    });
    let release = std::thread::spawn(move || std::fs::write(gate, b"continue\n"));
    window
        .condition(&view, |view, _| {
            view.runtime_startup_error.is_some() && view.runtime_bootstrap_task.is_none()
        })
        .await;
    release.join().unwrap().unwrap();
    window.run_until_parked();
    window.update(|window, _| {
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            !snapshots
                .iter()
                .any(|item| item.label() == Some("Connecting…"))
        );
        assert!(
            snapshots
                .iter()
                .any(|item| item.label() == Some("Reconnect") && item.disabled() != Some(true))
        );
    });
}

#[gpui::test]
async fn retained_startup_details_does_not_expand_a_new_failure_or_pending_retry(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::{InputEvent as _, MouseButton, MouseDownEvent, MouseUpEvent};

    let clock = cx.executor();
    clock.allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell = controlled_shell(root.path(), "exit 7");
    let launch = failed_login_launch(cx, root.path(), &shell);
    let (view, window) = mount_shell_with_toasts(cx, launch);
    window
        .condition(&view, |view, _| {
            view.runtime_startup_error.is_some() && view.runtime_bootstrap_task.is_none()
        })
        .await;
    window.run_until_parked();
    clock.advance_clock(std::time::Duration::from_secs(8));
    window.run_until_parked();
    clock.advance_clock(std::time::Duration::from_millis(300));
    window.run_until_parked();
    for retry in [false, true] {
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let position = gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| item.visible() && item.label() == Some("Details"))
                .expect("mounted startup Details")
                .bounds()
                .center();
            view.update(cx, |shell, cx| {
                if retry {
                    shell.retry_runtime_host(cx);
                    assert!(shell.runtime_bootstrap_task.is_some());
                } else {
                    let text = shell.runtime_startup_error.as_ref().unwrap().to_string();
                    shell.runtime_startup_error = Some(text.into());
                    cx.notify();
                }
            });
            let previous_focus = window.focused(cx);
            window.dispatch_event(
                MouseDownEvent {
                    position,
                    modifiers: Modifiers::default(),
                    button: MouseButton::Left,
                    click_count: 1,
                    first_mouse: false,
                }
                .to_platform_input(),
                cx,
            );
            window.dispatch_event(
                MouseUpEvent {
                    position,
                    modifiers: Modifiers::default(),
                    button: MouseButton::Left,
                    click_count: 1,
                }
                .to_platform_input(),
                cx,
            );
            assert_eq!(
                window.focused(cx),
                previous_focus,
                "stale Details must not take focus before redraw"
            );
            window.draw(cx).clear(cx);
            assert!(
                !gpui_kit::base::test_support::snapshots(window)
                    .iter()
                    .any(|item| item.label() == Some("Close")),
                "retained Details must not expand a replacement or pending Retry"
            );
        });
    }
    window
        .condition(&view, |view, _| view.runtime_bootstrap_task.is_none())
        .await;
}

#[gpui::test]
#[expect(
    clippy::disallowed_methods,
    reason = "GPUI animation uses wall-clock time"
)]
async fn retained_startup_retry_does_not_retry_a_replacement_failure(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::{InputEvent as _, MouseButton, MouseDownEvent, MouseUpEvent};

    let clock = cx.executor();
    clock.allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell = controlled_shell(root.path(), "exit 7");
    let launch = failed_login_launch(cx, root.path(), &shell);
    let (view, window) = mount_shell_with_toasts(cx, launch);
    window
        .condition(&view, |view, _| {
            view.runtime_startup_error.is_some() && view.runtime_bootstrap_task.is_none()
        })
        .await;
    for (id, expire) in [
        ("runtime-bootstrap-retry", false),
        ("runtime-bootstrap-content-retry", true),
    ] {
        if expire {
            window.run_until_parked();
            let details = window.update(|window, cx| {
                window.draw(cx).clear(cx);
                gpui_kit::base::test_support::snapshots(window)
                    .iter()
                    .find(|item| item.label() == Some("Details"))
                    .expect("startup Details")
                    .bounds()
                    .center()
            });
            window.simulate_click(details, Modifiers::default());
            window.update(|window, cx| window.draw(cx).clear(cx));
            std::thread::sleep(std::time::Duration::from_millis(400));
            let dismiss = window.update(|window, cx| {
                window.draw(cx).clear(cx);
                gpui_kit::base::test_support::snapshots(window)
                    .iter()
                    .find(|item| item.label() == Some("Dismiss notice"))
                    .expect("startup Dismiss notice")
                    .bounds()
                    .center()
            });
            window.simulate_click(dismiss, Modifiers::default());
            clock.advance_clock(std::time::Duration::from_secs(1));
            window.run_until_parked();
            window.update(|window, cx| {
                assert!(!gpui_component::WindowExt::has_active_dialog(window, cx));
            });
        }
        let id = gpui::ElementId::from(id);
        let items = crate::notification_test_support::wait_for_rendered_view(
            window,
            std::time::Duration::from_secs(5),
            |items| {
                items
                    .iter()
                    .any(|item| item.visible() && item.path().last() == Some(&id))
            },
        )
        .await;
        let position = items
            .iter()
            .find(|item| item.visible() && item.path().last() == Some(&id))
            .unwrap()
            .bounds()
            .center();
        window.update(|window, cx| {
            window.dispatch_event(
                MouseDownEvent {
                    position,
                    modifiers: Modifiers::default(),
                    button: MouseButton::Left,
                    click_count: 1,
                    first_mouse: false,
                }
                .to_platform_input(),
                cx,
            );
            view.update(cx, |shell, cx| {
                let text = shell.runtime_startup_error.as_ref().unwrap().to_string();
                shell.runtime_startup_error = Some(text.into());
                cx.notify();
            });
            window.dispatch_event(
                MouseUpEvent {
                    position,
                    modifiers: Modifiers::default(),
                    button: MouseButton::Left,
                    click_count: 1,
                }
                .to_platform_input(),
                cx,
            );
            let shell = view.read(cx);
            assert!(
                shell.runtime_bootstrap_task.is_none(),
                "stale {id:?} must not retry a same-copy replacement"
            );
            assert!(
                shell.runtime_startup_toast_failure.is_some()
                    || shell.runtime_startup_toast_dismissed.is_some(),
                "stale Retry must not dismiss the current recovery"
            );
        });
    }
}

#[gpui::test]
async fn stale_startup_details_cannot_dismiss_a_replacement_failure(cx: &mut gpui::TestAppContext) {
    use gpui::{InputEvent as _, MouseButton, MouseDownEvent, MouseUpEvent};

    cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell = controlled_shell(root.path(), "exit 7");
    let launch = failed_login_launch(cx, root.path(), &shell);
    let (view, window) = mount_shell_with_toasts(cx, launch);
    window
        .condition(&view, |view, _| {
            view.runtime_startup_error.is_some() && view.runtime_bootstrap_task.is_none()
        })
        .await;
    let items = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| items.iter().any(|item| item.label() == Some("Details")),
    )
    .await;
    let details = items
        .iter()
        .find(|item| item.label() == Some("Details"))
        .unwrap();
    window.simulate_click(details.bounds().center(), Modifiers::default());
    let position = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Dismiss notice"))
            .unwrap()
            .bounds()
            .center()
    });
    window.update(|window, cx| {
        window.dispatch_event(
            MouseDownEvent {
                position,
                modifiers: Modifiers::default(),
                button: MouseButton::Left,
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        view.update(cx, |shell, cx| {
            let text = shell.runtime_startup_error.as_ref().unwrap().to_string();
            shell.runtime_startup_error = Some(text.into());
            cx.notify();
        });
        window.dispatch_event(
            MouseUpEvent {
                position,
                modifiers: Modifiers::default(),
                button: MouseButton::Left,
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
        assert!(view.read(cx).runtime_startup_toast_dismissed.is_none());
    });
}

#[gpui::test]
async fn startup_toast_clears_the_welcome_hero_and_composer(test_cx: &mut gpui::TestAppContext) {
    use gpui::{px, size};

    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell = controlled_shell(root.path(), "printf private-shell-output >&2; exit 7");
    let launch = failed_login_launch(test_cx, root.path(), &shell);
    let (view, window) = mount_shell_with_toasts(test_cx, launch);
    window.simulate_resize(size(px(1280.), px(800.)));
    window
        .condition(&view, |view, _| {
            view.runtime_startup_error.is_some() && view.runtime_bootstrap_task.is_none()
        })
        .await;
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Couldn’t start agents."))
                && items
                    .iter()
                    .any(|item| item.label() == Some("Welcome to Hull"))
        },
    )
    .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    let toast = window.debug_bounds("hull-toasts-flow-scroll").unwrap();
    let welcome_content = window.update(|window, cx| {
        let root = window.root::<gpui_kit::base::Root>().flatten().unwrap();
        let content = root.read(cx).content_obstructions().to_vec();
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(snapshots.iter().any(|item| item.label() == Some("Retry")));
        assert!(snapshots.iter().any(|item| item.label() == Some("Details")));
        assert!(!snapshots.iter().any(|item| item.label() == Some("Dismiss")));
        content
    });
    assert!(!welcome_content.is_empty(), "Welcome geometry is measured");
    for (bounds, _) in &welcome_content {
        assert!(
            toast.bottom() + px(12.) <= bounds.top() || bounds.bottom() + px(12.) <= toast.top(),
            "top stack {toast:?} must clear Welcome content {bounds:?}"
        );
    }
    let settings_content = window.update(|window, cx| {
        view.update(cx, |shell, cx| shell.open_settings(window, cx));
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
        let root = window.root::<gpui_kit::base::Root>().flatten().unwrap();
        root.read(cx).content_obstructions().to_vec()
    });
    assert!(!settings_content.is_empty(), "Settings content is measured");
    assert_ne!(
        settings_content, welcome_content,
        "navigation clears Welcome geometry"
    );
    assert!(window.debug_bounds("settings-page-scroll").is_some());
    assert!(window.debug_bounds("hull-welcome-scroll").is_none());
}

#[gpui::test]
async fn failed_startup_keeps_inbox_recovery_in_the_shared_toast(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell = controlled_shell(root.path(), "exit 7");
    let launch = failed_login_launch(test_cx, root.path(), &shell);
    let (view, window) = mount_shell_with_toasts(test_cx, launch);
    window
        .condition(&view, |view, _| {
            view.runtime_startup_error.is_some() && view.runtime_bootstrap_task.is_none()
        })
        .await;
    window.update(|window, cx| view.update(cx, |shell, cx| shell.enter_inbox(window, cx)));
    let items = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Open Settings"))
                && items
                    .iter()
                    .any(|item| item.label() == Some("Couldn’t start agents."))
        },
    )
    .await;
    for label in ["Retry", "Details"] {
        assert!(items.iter().any(|item| item.label() == Some(label)));
    }
    assert!(!items.iter().any(|item| item.label() == Some("Dismiss")));
    let settings = items
        .iter()
        .find(|item| item.label() == Some("Open Settings"))
        .unwrap();
    let content = window.debug_bounds("inbox-runtime-content").unwrap();
    assert_eq!(
        settings.bounds().top(),
        content.top() + gpui::px(crate::theme::spacing::SM)
    );
}

#[gpui::test]
async fn failed_login_details_start_collapsed_and_expand_on_request(
    test_cx: &mut gpui::TestAppContext,
) {
    use gpui::{px, size};

    let clock = test_cx.executor();
    clock.allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell = controlled_shell(
        root.path(),
        "printf x >> \"$HOME/attempts\"; printf private-shell-output >&2; exit 7",
    );
    let launch = failed_login_launch(test_cx, root.path(), &shell);
    let (view, window) = mount_shell_with_toasts(test_cx, launch);
    window
        .condition(&view, |view, _| {
            view.runtime_startup_error.is_some() && view.runtime_bootstrap_task.is_none()
        })
        .await;
    let snapshots = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Couldn’t start agents."))
        },
    )
    .await;
    assert!(snapshots.iter().any(|item| item.label() == Some("Details")));
    clock.advance_clock(std::time::Duration::from_secs(8));
    window.run_until_parked();
    clock.advance_clock(std::time::Duration::from_millis(300));
    window.run_until_parked();
    let snapshots = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
    });
    window.simulate_resize(size(px(760.), px(800.)));
    for target in ["Retry", "Details"] {
        assert!(
            (0..32).any(|_| {
                window.simulate_keystrokes("tab");
                window.update(|window, cx| {
                    window.draw(cx).clear(cx);
                    let viewport = window.viewport_size();
                    gpui_kit::base::test_support::snapshots(window)
                        .iter()
                        .any(|item| {
                            item.label() == Some(target)
                                && item.focused() == Some(true)
                                && item.bounds().top() >= gpui::px(0.)
                                && item.bounds().bottom() <= viewport.height
                        })
                })
            }),
            "{target} must receive visible keyboard focus"
        );
    }
    {
        for expected in ["Couldn’t start agents.", "Retry", "Details"] {
            assert!(
                snapshots.iter().any(|item| item.label() == Some(expected)),
                "the collapsed page shows: {expected}"
            );
        }
        assert!(!snapshots.iter().any(|item| {
            item.label().is_some_and(|label| {
                label.contains("prepare your environment") || label.contains("private-shell-output")
            })
        }));
    }
    assert_eq!(std::fs::read(root.path().join("attempts")).unwrap(), b"x");
    window.simulate_keystrokes("enter");
    window.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(snapshots.iter().any(|item| {
            item.label()
                .is_some_and(|label| label == "Hull couldn’t prepare your environment. Check your account settings, then retry.")
        }));
        assert!(
            snapshots
                .iter()
                .any(|item| item.label().is_some_and(|label| label == "Details"))
        );
        assert!(!snapshots.iter().any(|item| {
            item.label()
                .is_some_and(|label| label.contains("private-shell-output"))
        }));
        assert!(snapshots.iter().any(|item| item.label() == Some("Dismiss notice")));
    });
    let panel = window
        .debug_bounds("dialog-0")
        .expect("startup details dialog");
    window.update(|window, cx| {
        assert!(gpui_component::WindowExt::has_active_dialog(window, cx));
        assert!(panel.size.width <= px(440.));
        assert!(panel.left() >= px(0.) && panel.right() <= window.viewport_size().width);
    });
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots
                .iter()
                .any(|item| { item.label() == Some("Details") && item.focused() == Some(true) })
        );
        assert!(!snapshots.iter().any(|item| item.label() == Some("Close")));
    });
    window.simulate_keystrokes("enter");
    window.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    assert!(
        (0..16).any(|_| {
            window.simulate_keystrokes("tab");
            window.update(|window, cx| {
                window.draw(cx).clear(cx);
                gpui_kit::base::test_support::snapshots(window)
                    .iter()
                    .any(|item| item.label() == Some("Close") && item.focused() == Some(true))
            })
        }),
        "Close must be keyboard reachable"
    );
    window.simulate_keystrokes("enter");
    window.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    clock.advance_clock(std::time::Duration::from_millis(300));
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots
                .iter()
                .any(|item| { item.label() == Some("Details") && item.focused() == Some(true) })
        );
        assert!(!snapshots.iter().any(|item| item.label() == Some("Close")));
    });
}

#[gpui::test]
#[expect(
    clippy::disallowed_methods,
    reason = "GPUI animation uses wall-clock time"
)]
async fn failed_login_retry_survives_dismissal_and_collapses_details(
    test_cx: &mut gpui::TestAppContext,
) {
    let clock = test_cx.executor();
    clock.allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell = controlled_shell(
        root.path(),
        "printf x >> \"$HOME/attempts\"; printf private-shell-output >&2; exit 7",
    );
    let launch = failed_login_launch(test_cx, root.path(), &shell);
    let (view, window) = mount_shell_with_toasts(test_cx, launch);
    window
        .condition(&view, |view, _| {
            view.runtime_startup_error.is_some() && view.runtime_bootstrap_task.is_none()
        })
        .await;
    let snapshots = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Couldn’t start agents."))
        },
    )
    .await;
    assert_eq!(
        snapshots
            .iter()
            .filter(|item| item.label() == Some("Retry"))
            .count(),
        1
    );
    clock.advance_clock(std::time::Duration::from_secs(8));
    window.run_until_parked();
    clock.advance_clock(std::time::Duration::from_millis(300));
    window.run_until_parked();
    let details = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Details"))
            .expect("startup Details")
            .bounds()
    });
    window.simulate_click(details.center(), Modifiers::default());
    window.update(|window, cx| window.draw(cx).clear(cx));
    std::thread::sleep(std::time::Duration::from_millis(400));
    clock.advance_clock(std::time::Duration::from_millis(300));
    window.run_until_parked();
    let dismiss_bounds = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Dismiss notice"))
            .expect("startup Dismiss notice")
            .bounds()
    });
    window.simulate_click(dismiss_bounds.center(), Modifiers::default());
    clock.advance_clock(std::time::Duration::from_secs(1));
    window.run_until_parked();
    let details_bounds = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| {
                item.label() == Some("Details")
                    && item.path().last()
                        == Some(&gpui::ElementId::from("runtime-bootstrap-content-details"))
            })
            .expect("contextual details action")
            .bounds()
    });
    window.simulate_click(details_bounds.center(), Modifiers::default());
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(gpui_component::WindowExt::has_active_dialog(window, cx));
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| {
                    item.label()
                        .is_some_and(|label| label.contains("prepare your environment"))
                })
        );
    });
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        assert!(view.read(cx).runtime_startup_error.is_some());
        assert!(view.read(cx).runtime_bootstrap_task.is_none());
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let mut retry = snapshots
            .iter()
            .filter(|item| item.label() == Some("Retry starting Hull"));
        let content_retry = retry.next().expect("content Retry after dismissal");
        assert_eq!(
            content_retry.path().last(),
            Some(&gpui::ElementId::from("runtime-bootstrap-content-retry"))
        );
        assert!(retry.next().is_none());
    });
    assert!((0..32).any(|_| {
        window.simulate_keystrokes("tab");
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| {
                    item.label() == Some("Retry starting Hull") && item.focused() == Some(true)
                })
        })
    }));
    assert_eq!(std::fs::read(root.path().join("attempts")).unwrap(), b"x");
    window.simulate_keystrokes("enter");
    window.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    window
        .condition(&view, |view, _| view.runtime_bootstrap_task.is_none())
        .await;
    assert_eq!(std::fs::read(root.path().join("attempts")).unwrap(), b"xx");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(snapshots.iter().any(|item| item.label() == Some("Details")));
        assert!(!snapshots.iter().any(|item| {
            item.label()
                .is_some_and(|label| label.contains("prepare your environment"))
        }));
    });
}

#[gpui::test]
async fn the_missing_model_microphone_opens_settings_on_the_voice_page(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    // A scratch data directory holds no voice model, so the composer's microphone has nothing to record.
    let microphone = |items: &[gpui_kit::base::test_support::ElementSnapshot]| {
        items
            .iter()
            .find(|item| {
                item.label()
                    .is_some_and(|label| label.starts_with("Dictate unavailable"))
            })
            .map(|item| item.bounds().center())
    };
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| microphone(items).is_some(),
    )
    .await;
    let center = window.update(|window, _| {
        microphone(&gpui_kit::base::test_support::snapshots(window)).expect("microphone is drawn")
    });
    window.simulate_click(center, Modifiers::default());
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Download voice model"))
        },
    )
    .await;
}

#[gpui::test]
async fn reopening_settings_in_one_session_shows_the_page_last_used(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    let shortcuts_page = |items: &[gpui_kit::base::test_support::ElementSnapshot]| {
        items
            .iter()
            .any(|item| item.label() == Some("Show keymap file in Finder"))
    };
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.open_settings(window, cx);
            shell
                .settings_view
                .as_ref()
                .unwrap()
                .update(cx, |view, cx| {
                    view.select_page(crate::settings_view::SettingsPage::Shortcuts, cx);
                });
            shell.return_from_settings(window, cx);
            shell.open_settings(window, cx);
        });
    });
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        shortcuts_page,
    )
    .await;
    assert_eq!(window.window_title().as_deref(), Some("Settings"));
    window.update(|window, cx| {
        assert!(shell.update(cx, |shell, cx| shell.return_from_settings(window, cx)));
    });
    assert_eq!(window.window_title().as_deref(), Some("Hull"));
}
