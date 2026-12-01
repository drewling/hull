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

#[gpui::test]
async fn dismissed_retry_accepts_only_the_current_voice_visit(test_cx: &mut gpui::TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    // The parent file prevents the installer from creating its local staging folder or downloading.
    let blocked_parent = root.path().join("file");
    std::fs::write(&blocked_parent, b"fixture").unwrap();
    let (view, window, _runtime) = card(test_cx, blocked_parent.join("artifacts"));
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.finish(&Ok(Err(VoiceError::ChecksumMismatch)), cx);
            view.failure_dismissed = true;
            let failure = view.state.clone();
            let old_visit = view.active.clone();
            view.set_active(false, cx);
            view.set_active(true, cx);

            view.activate((&failure, old_visit.as_ref()), None, false, window, cx);
            assert!(matches!(view.state, InstallState::Failed(..)));
            assert!(view.task.is_none());

            let current_visit = view.active.clone();
            view.activate((&failure, current_visit.as_ref()), None, false, window, cx);
            assert!(matches!(view.state, InstallState::Installing(_)));
            assert!(view.task.is_some());
        });
    });
}

#[gpui::test]
async fn failed_replacement_keeps_incomplete_status(test_cx: &mut gpui::TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    model_files(root.path());
    let (view, window, _runtime) = card(test_cx, root.path().to_path_buf());
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.finish(&Ok(Err(VoiceError::ChecksumMismatch)), cx);
        });
    });
    let shown = labels(window);
    assert!(shown.iter().any(|label| label == "Installation incomplete"));
    assert!(!shown.iter().any(|label| label == "Not installed"));
}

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
async fn kept_model_folder_is_named_without_retry_or_modifying_it(
    test_cx: &mut gpui::TestAppContext,
) {
    let root = tempfile::tempdir().unwrap();
    let kept = root.path().join("kept\u{202e}folder");
    std::fs::create_dir(&kept).unwrap();
    std::fs::write(kept.join("mine"), b"keep").unwrap();
    let (view, window, _runtime) = card(test_cx, root.path().to_path_buf());
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.finish(&Ok(Err(VoiceError::FolderKept(kept.clone()))), cx);
            let (status, detail, action) = view.copy();
            assert_eq!(status, "Model folder kept");
            assert!(detail.contains("keptfolder"));
            assert!(!detail.contains('\u{202e}'));
            assert_eq!(action, None);
        });
    });
    let shown = labels(window);
    assert!(shown.iter().any(|label| label == "Model folder kept"));
    assert!(!shown.iter().any(|label| label == "Retry"));
    assert_eq!(std::fs::read(kept.join("mine")).unwrap(), b"keep");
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
async fn model_named_files_with_no_hull_notice_show_as_untouched_from_the_start(
    test_cx: &mut gpui::TestAppContext,
) {
    let root = tempfile::tempdir().unwrap();
    let directory = model_files(root.path());
    std::fs::write(directory.join("tokens.txt"), b"mine").unwrap();
    let (view, window, _runtime) = card(test_cx, root.path().to_path_buf());
    window.update(|_, cx| assert_eq!(view.read(cx).state, InstallState::Blocked));
    let shown = labels(window);
    assert!(
        !shown.iter().any(|label| label.contains("Download")),
        "{shown:?}"
    );
    assert_eq!(
        std::fs::read(directory.join("tokens.txt")).unwrap(),
        b"mine"
    );
}

#[gpui::test]
async fn a_stopped_replacement_leaves_the_incomplete_model_and_its_card_as_they_were(
    test_cx: &mut gpui::TestAppContext,
) {
    let root = tempfile::tempdir().unwrap();
    let directory = model_files(root.path());
    std::fs::write(directory.join("tokens.txt"), b"partial").unwrap();
    std::fs::write(directory.join("NOTICE.txt"), HULL_NOTICE).unwrap();
    let (view, window, _runtime) = card(test_cx, root.path().to_path_buf());
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.finish(&Ok(Err(VoiceError::Cancelled)), cx);
        });
        assert_eq!(view.read(cx).state, InstallState::Incomplete);
    });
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
async fn present_model_files_are_named_without_claiming_validation(
    test_cx: &mut gpui::TestAppContext,
) {
    let root = tempfile::tempdir().unwrap();
    let directory = model_files(root.path());
    for name in [
        "encoder.int8.onnx",
        "decoder.int8.onnx",
        "joiner.int8.onnx",
        "tokens.txt",
    ] {
        std::fs::write(directory.join(name), b"x").unwrap();
    }
    let (view, window, _runtime) = card(test_cx, root.path().to_path_buf());
    window.update(|_, cx| assert_eq!(view.read(cx).state, InstallState::Installed));
    let shown = labels(window);
    assert!(shown.iter().any(|label| label == "Model files present"));
    assert!(shown.iter().any(|label| label == "NVIDIA · CC BY 4.0"));
    assert!(!shown.iter().any(|label| label.contains("Download")));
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
async fn enter_cancels_an_install_and_escape_does_not(test_cx: &mut gpui::TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (view, window, _runtime) = card(test_cx, root.path().to_path_buf());
    let cancellation = CancellationToken::new();
    // The state a running install is in, without starting a download in a test.
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.cancellation = Some(cancellation.clone());
            view.state = InstallState::Installing(InstallPhase::Verifying);
            cx.notify();
        });
    });
    labels(window);
    window.update(|window, cx| window.focus_next(cx));
    let press = |window: &mut gpui::VisualTestContext, key: &str| {
        let keystroke = gpui::Keystroke::parse(key).unwrap();
        window.simulate_event(gpui::KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        window.simulate_event(gpui::KeyUpEvent { keystroke });
    };
    press(window, "escape");
    assert!(
        !cancellation.is_cancelled(),
        "Escape never stops an install"
    );
    press(window, "enter");
    assert!(cancellation.is_cancelled());
    window.update(|_, cx| assert_eq!(view.read(cx).state, InstallState::Cancelling));
}

#[gpui::test]
async fn download_progress_is_a_named_determinate_control(test_cx: &mut gpui::TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (view, window, _runtime) = card(test_cx, root.path().to_path_buf());
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.state = InstallState::Installing(InstallPhase::Downloading {
                bytes: MODEL_DOWNLOAD_BYTES / 2,
            });
            cx.notify();
        });
        assert!((view.read(cx).download_fraction().unwrap() - 0.5).abs() < 0.001);
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| {
                    item.role() == Some(gpui::Role::ProgressIndicator)
                        && item.label() == Some("Voice model download")
                })
        );
    });
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.state = InstallState::Installing(InstallPhase::Verifying);
            cx.notify();
        });
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.role() == Some(gpui::Role::ProgressIndicator))
        );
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
async fn finished_install_keeps_focus_in_the_voice_card(test_cx: &mut gpui::TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (view, window, _runtime) = card(test_cx, root.path().to_path_buf());
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.state = InstallState::Installing(InstallPhase::Verifying);
            cx.notify();
        });
    });
    labels(window);
    window.update(|window, cx| window.focus_next(cx));
    window.update(|window, _| {
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| { item.label() == Some("Cancel") && item.focused() == Some(true) })
        );
    });
    window.update(|_, cx| view.update(cx, |view, cx| view.finish(&Ok(Ok(true)), cx)));
    labels(window);
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            view.read(cx).focus_anchor.contains_focused(window, cx),
            "finishing must not leave focus on the removed Cancel button"
        );
    });
}

#[gpui::test]
async fn focus_returns_to_the_button_after_a_cancelled_install(test_cx: &mut gpui::TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (view, window, _runtime) = card(test_cx, root.path().to_path_buf());
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.cancellation = Some(CancellationToken::new());
            view.state = InstallState::Installing(InstallPhase::Verifying);
            cx.notify();
        });
    });
    labels(window);
    window.update(|window, cx| window.focus_next(cx));
    // While cancelling there is no button, so focus has nowhere to stay.
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            let token = view.cancellation.clone().unwrap();
            view.cancel(&token, true, window, cx);
        })
    });
    labels(window);
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.finish(&Ok(Err(VoiceError::Cancelled)), cx);
        });
    });
    for _ in 0..3 {
        window.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
    }
    window.update(|window, _| {
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Download voice model")
                    && item.focused() == Some(true)),
            "focus is back on the Download button"
        );
    });
}

struct VoiceFocusHarness {
    card: gpui::Entity<VoiceInstall>,
    other: FocusHandle,
}

impl Render for VoiceFocusHarness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
        div().child(self.card.clone()).child(
            div()
                .track_focus(&self.other)
                .tab_stop(true)
                .child("Other control"),
        )
    }
}

#[gpui::test]
async fn install_completion_does_not_take_newer_focus(test_cx: &mut gpui::TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    test_cx.update(crate::theme::init_test_app);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let handle = runtime.handle().clone();
    let path = root.path().to_path_buf();
    let (host, window) = test_cx.add_window_view(move |window, cx| VoiceFocusHarness {
        card: cx.new(|cx| VoiceInstall::new(path, handle, window.window_handle(), cx)),
        other: cx.focus_handle(),
    });
    let (view, other) = window.update(|_, cx| {
        let host = host.read(cx);
        (host.card.clone(), host.other.clone())
    });
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.state = InstallState::Installing(InstallPhase::Verifying);
            cx.notify();
        })
    });
    labels(window);
    window.update(|window, cx| window.focus_next(cx));
    window.update(|_, cx| view.update(cx, |view, cx| view.finish(&Ok(Ok(true)), cx)));
    labels(window);
    window.update(|window, cx| other.focus(window, cx));
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(other.is_focused(window), "a newer focus move must win");
    });
}

#[gpui::test]
async fn cancel_completion_does_not_take_focus_from_another_control(
    test_cx: &mut gpui::TestAppContext,
) {
    let root = tempfile::tempdir().unwrap();
    test_cx.update(crate::theme::init_test_app);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let handle = runtime.handle().clone();
    let path = root.path().to_path_buf();
    let (host, window) = test_cx.add_window_view(move |window, cx| VoiceFocusHarness {
        card: cx.new(|cx| VoiceInstall::new(path, handle, window.window_handle(), cx)),
        other: cx.focus_handle(),
    });
    let (view, other) = window.update(|_, cx| {
        let host = host.read(cx);
        (host.card.clone(), host.other.clone())
    });
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.cancellation = Some(CancellationToken::new());
            view.state = InstallState::Installing(InstallPhase::Verifying);
            cx.notify();
        })
    });
    labels(window);
    window.update(|window, cx| window.focus_next(cx));
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            let token = view.cancellation.clone().unwrap();
            view.cancel(&token, true, window, cx);
        })
    });
    labels(window);
    window.update(|window, cx| other.focus(window, cx));
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.finish(&Ok(Err(VoiceError::Cancelled)), cx)
        })
    });
    for _ in 0..3 {
        window.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
    }
    window.update(|window, _| {
        assert!(
            other.is_focused(window),
            "completion must not steal newer focus"
        )
    });
}

#[gpui::test]
async fn a_pointer_cancel_does_not_pull_focus_onto_the_button(test_cx: &mut gpui::TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (view, window, _runtime) = card(test_cx, root.path().to_path_buf());
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.cancellation = Some(CancellationToken::new());
            view.state = InstallState::Installing(InstallPhase::Verifying);
            cx.notify();
        });
    });
    labels(window);
    window.update(|window, cx| window.focus_next(cx));
    let cancel = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let item = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Cancel"))
            .unwrap();
        assert_eq!(item.focused(), Some(true));
        item.bounds().center()
    });
    window.simulate_click(cancel, gpui::Modifiers::default());
    window.update(|_, cx| assert!(!view.read(cx).restore_focus));
    labels(window);
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.finish(&Ok(Err(VoiceError::Cancelled)), cx);
        });
    });
    for _ in 0..3 {
        window.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
    }
    window.update(|window, _| {
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Download voice model")
                    && item.focused() == Some(true)),
            "focus stays where the user left it"
        );
    });
}
