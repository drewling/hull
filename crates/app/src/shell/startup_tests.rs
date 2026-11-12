use super::AppShell;
use gpui::Modifiers;
use std::{os::unix::fs::PermissionsExt, path::Path};

fn controlled_shell(root: &Path, body: &str) -> std::path::PathBuf {
    let shell = root.join("login-shell");
    std::fs::write(
        &shell,
        format!("#!/bin/sh\n[ \"$1\" = -l ] && [ \"$2\" = -c ] || exit 9\n{body}\n"),
    )
    .unwrap();
    std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o700)).unwrap();
    shell
}

fn scratch_launch(root: &Path, shell: &Path) -> crate::launch::AppLaunch {
    crate::launch::AppLaunch {
        data_dir: Some(root.to_owned()),
        shell_path: Some(shell.to_owned()),
        inherited_shell_environment: vec![
            ("HOME".into(), root.as_os_str().to_owned()),
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("SHELL".into(), "/bin/sh".into()),
        ],
        fixture: None,
    }
}

#[gpui::test]
async fn failed_login_shell_is_visible_and_retry_runs_it_again(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell = controlled_shell(
        root.path(),
        "printf x >> \"$HOME/attempts\"; printf private-shell-output >&2; exit 7",
    );
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::load_from_path(
            root.path().join("keymap.json"),
        ));
    });
    let launch = scratch_launch(root.path(), &shell);
    let (view, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&view, |view, _| {
            view.runtime_startup_error.is_some() && view.runtime_bootstrap_task.is_none()
        })
        .await;
    let retry_bounds = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(snapshots.iter().any(|s| {
            s.label()
                .is_some_and(|label| label == "Hull could not load your login shell environment.")
        }));
        assert!(!snapshots.iter().any(|s| {
            s.label()
                .is_some_and(|label| label.contains("private-shell-output"))
        }));
        snapshots
            .iter()
            .find(|s| s.label().is_some_and(|label| label == "Retry"))
            .expect("visible retry action")
            .bounds()
    });
    assert_eq!(std::fs::read(root.path().join("attempts")).unwrap(), b"x");
    window.simulate_click(retry_bounds.center(), Modifiers::default());
    window
        .condition(&view, |view, _| view.runtime_bootstrap_task.is_none())
        .await;
    assert_eq!(std::fs::read(root.path().join("attempts")).unwrap(), b"xx");
}
