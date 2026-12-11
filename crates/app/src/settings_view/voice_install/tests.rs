use super::*;

fn card(
    test_cx: &mut gpui::TestAppContext,
    root: PathBuf,
) -> (
    gpui::Entity<VoiceInstall>,
    &mut gpui::VisualTestContext,
    tokio::runtime::Runtime,
) {
    test_cx.update(crate::theme::init_test_app);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let handle = runtime.handle().clone();
    let mut card = None;
    let (_, window) = test_cx.add_window_view(|window, cx| {
        let handle_window = window.window_handle();
        let view = cx.new(|cx| {
            let mut card = VoiceInstall::new(root, handle, handle_window, cx);
            card.set_active(true, cx);
            card
        });
        card = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = card.unwrap();
    (view, window, runtime)
}

/// The notice Hull writes beside every model it installs; the card treats a partial folder as
/// Hull's own only when this exact text is there (kept in step with `hull_voice`'s attribution).
const HULL_NOTICE: &str = "Parakeet TDT 0.6B v3 int8 by NVIDIA. Licensed under CC BY 4.0.\nSource: https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3\nLicense: https://creativecommons.org/licenses/by/4.0/\n";

fn model_files(root: &std::path::Path) -> PathBuf {
    let directory = hull_voice::model_directory(root);
    std::fs::create_dir_all(&directory).unwrap();
    directory
}

fn labels(window: &mut gpui::VisualTestContext) -> Vec<String> {
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .filter_map(|item| item.label().map(str::to_owned))
            .collect()
    })
}

#[gpui::test]
async fn an_incomplete_model_offers_download_again_and_is_left_alone_until_then(
    test_cx: &mut gpui::TestAppContext,
) {
    let root = tempfile::tempdir().unwrap();
    let directory = model_files(root.path());
    std::fs::write(directory.join("tokens.txt"), b"partial").unwrap();
    std::fs::write(directory.join("NOTICE.txt"), HULL_NOTICE).unwrap();
    let (view, window, _runtime) = card(test_cx, root.path().to_path_buf());
    window.update(|_, cx| assert_eq!(view.read(cx).state, InstallState::Incomplete));
    let shown = labels(window);
    assert!(
        shown.iter().any(|label| label == "Download again"),
        "{shown:?}"
    );
    assert!(
        !shown.iter().any(|label| label == "Download voice model"),
        "{shown:?}"
    );
    // Opening or drawing the page never touches the files.
    assert_eq!(
        std::fs::read(directory.join("tokens.txt")).unwrap(),
        b"partial"
    );
}

#[gpui::test]
async fn a_plain_file_where_the_model_belongs_is_left_alone_and_says_so(
    test_cx: &mut gpui::TestAppContext,
) {
    let root = tempfile::tempdir().unwrap();
    let directory = hull_voice::model_directory(root.path());
    std::fs::create_dir_all(directory.parent().unwrap()).unwrap();
    std::fs::write(&directory, b"not a folder").unwrap();
    let (view, window, _runtime) = card(test_cx, root.path().to_path_buf());
    // Hull cannot show it wrote a plain file, so the card says so on first render and offers no
    // action; the installer's own refusal is covered in hull-voice.
    window.update(|_, cx| assert_eq!(view.read(cx).state, InstallState::Blocked));
    assert_eq!(std::fs::read(&directory).unwrap(), b"not a folder");
    let shown = labels(window);
    window.update(|_, cx| {
        let (status, _, action) = view.read(cx).copy();
        assert_eq!(status, "Model folder left untouched");
        assert_eq!(
            action, None,
            "no action for a location Hull must not replace"
        );
    });
    assert!(
        !shown.iter().any(|label| label.contains("Download")),
        "no action is offered for a location Hull must not replace"
    );
}

#[gpui::test]
async fn tab_reaches_download_and_cancelling_is_not_an_error(test_cx: &mut gpui::TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (view, window, _runtime) = card(test_cx, root.path().to_path_buf());
    assert!(
        labels(window)
            .iter()
            .any(|label| label == "Download voice model")
    );
    window.update(|window, cx| window.focus_next(cx));
    window.update(|window, _| {
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Download voice model")
                    && item.focused() == Some(true)),
            "Tab reaches the Download action"
        );
    });
    // A stop reported by the installer returns the card to where it began, with no error text.
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.finish(&Ok(Err(VoiceError::Cancelled)), cx);
        });
        assert_eq!(view.read(cx).state, InstallState::NotInstalled);
    });
}

#[gpui::test]
async fn reopening_voice_rechecks_a_folder_moved_outside_hull(test_cx: &mut gpui::TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let directory = model_files(root.path());
    std::fs::write(directory.join("owned-by-user.txt"), b"keep").unwrap();
    let (view, window, _runtime) = card(test_cx, root.path().to_path_buf());
    window.update(|_, cx| {
        assert_eq!(view.read(cx).state, InstallState::Blocked);
        view.update(cx, |view, cx| view.set_active(false, cx));
    });

    let retained = root.path().join("retained");
    std::fs::rename(directory, &retained).unwrap();
    window.update(|_, cx| {
        view.update(cx, |view, cx| view.set_active(true, cx));
        assert_eq!(view.read(cx).state, InstallState::NotInstalled);
        assert!(view.read(cx).task.is_none());
    });
    assert!(
        labels(window)
            .iter()
            .any(|label| label == "Download voice model")
    );
    assert_eq!(
        std::fs::read(retained.join("owned-by-user.txt")).unwrap(),
        b"keep"
    );
}

#[gpui::test]
async fn keyboard_cancel_restores_focus_after_the_installer_stops(
    test_cx: &mut gpui::TestAppContext,
) {
    let root = tempfile::tempdir().unwrap();
    let (view, window, _runtime) = card(test_cx, root.path().to_path_buf());
    let token = CancellationToken::new();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.cancellation = Some(token.clone());
            view.state = InstallState::Installing(InstallPhase::Downloading { bytes: 1 });
            cx.notify();
        });
        window.draw(cx).clear(cx);
        window.focus_next(cx);
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| { item.label() == Some("Cancel") && item.focused() == Some(true) })
        );
    });
    window.simulate_keystrokes("enter");
    window.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    window.update(|_, cx| {
        assert!(token.is_cancelled());
        assert_eq!(view.read(cx).state, InstallState::Cancelling);
    });
    assert!(!labels(window).iter().any(|label| label == "Cancel"));
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.finish(&Ok(Err(VoiceError::Cancelled)), cx)
        });
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(snapshots.iter().any(|item| {
            item.label() == Some("Download voice model") && item.focused() == Some(true)
        }));
    });
}

#[gpui::test]
async fn compact_install_failure_keeps_retry_visible_and_keyboard_reachable(
    test_cx: &mut gpui::TestAppContext,
) {
    let root = tempfile::tempdir().unwrap();
    let (view, window, _runtime) = card(test_cx, root.path().to_path_buf());
    window.simulate_resize(gpui::size(px(360.), px(480.)));
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.finish(&Ok(Err(VoiceError::ChecksumMismatch)), cx);
        });
    });
    let shown = labels(window);
    assert!(shown.iter().any(|label| label == "Retry"));
    assert!(shown.iter().any(|label| label == "Not installed"));
    let dismiss = window.update(|window, cx| {
        assert_eq!(window.toasts(cx).len(), 1);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            !snapshots
                .iter()
                .any(|item| item.label() == Some("Retry voice install"))
        );
        snapshots
            .iter()
            .find(|item| item.label() == Some("Dismiss"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(dismiss, gpui::Modifiers::default());
    labels(window);
    window.update(|window, cx| {
        let anchor = view.read(cx).focus_anchor.clone();
        anchor.focus(window, cx);
        window.focus_next(cx);
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let retry = snapshots
            .iter()
            .find(|item| item.label() == Some("Retry voice install"))
            .unwrap();
        assert_eq!(retry.focused(), Some(true));
        let bounds = retry.bounds();
        assert!(
            bounds.left() >= px(0.) && bounds.right() <= px(360.),
            "{bounds:?}"
        );
        assert!(
            bounds.top() >= px(0.) && bounds.bottom() <= px(480.),
            "{bounds:?}"
        );
        assert!(
            view.read(cx).task.is_none(),
            "focus must not start a download"
        );
    });
}

#[gpui::test]
async fn retained_retry_does_not_start_a_later_failed_install(test_cx: &mut gpui::TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (view, window, _runtime) = card(test_cx, root.path().to_path_buf());
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.finish(&Ok(Err(VoiceError::ChecksumMismatch)), cx);
            let first_failure = view.state.clone();
            view.finish(&Ok(Err(VoiceError::ChecksumMismatch)), cx);
            let second_failure = view.state.clone();
            view.failure_dismissed = true;
            let visit = view.active.clone();
            view.activate((&first_failure, visit.as_ref()), None, false, window, cx);
            let (InstallState::Failed(current, _), InstallState::Failed(second, _)) =
                (&view.state, &second_failure)
            else {
                panic!("stale Retry must leave the second failure visible");
            };
            assert!(Arc::ptr_eq(current, second));
            assert!(view.task.is_none());
            assert_eq!(view.copy().2, Some("Retry voice install"));
        });
    });
}
