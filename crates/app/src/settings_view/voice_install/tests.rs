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
async fn dictation_keeps_privacy_and_license_visible_after_download(
    test_cx: &mut gpui::TestAppContext,
) {
    let root = tempfile::tempdir().unwrap();
    let (view, window, _runtime) = card(test_cx, root.path().to_path_buf());
    for (state, status) in [
        (
            InstallState::Installing(InstallPhase::Downloading {
                bytes: MODEL_DOWNLOAD_BYTES / 2,
            }),
            "Downloading",
        ),
        (InstallState::Installed, "Downloaded"),
    ] {
        window.update(|_, cx| {
            view.update(cx, |card, cx| {
                card.state = state;
                cx.notify();
            })
        });
        let shown = labels(window);
        assert!(shown.iter().any(|label| label == status), "{shown:?}");
        assert!(
            shown.iter().any(|label| label
                == "Audio stays on this device. Parakeet TDT 0.6B v3 int8 by NVIDIA · CC BY 4.0."),
            "{shown:?}"
        );
    }
}
