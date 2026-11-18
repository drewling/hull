//! The Voice page's model card. One explicit click starts the install; nothing downloads on its own.

use gpui::{
    Context, FocusHandle, InteractiveElement as _, Render, Task, Window, div, prelude::*, px,
};
use gpui_component::{Icon, Sizable as _, button::Button, h_flex};
use hull_voice::{InstallPhase, MODEL_DOWNLOAD_BYTES, VoiceError};
use std::path::PathBuf;
use tokio::{runtime::Handle, sync::watch};
use tokio_util::sync::CancellationToken;

use crate::theme::{ActiveHullTheme as _, BODY_SIZE, META_SIZE, SURFACE_RADIUS, spacing};

/// The action button's id. Its focus handle is the button's own, found again under this id.
const ACTION_ID: &str = "voice-model-action";

/// Card geometry from the approved frames: 20px inset, a 36px icon tile with a 24px glyph, and text
/// lines of 17px (title) and 15px (status and detail).
const CARD_INSET: f32 = 20.0;
const ICON_TILE: f32 = 36.0;
const ICON_GLYPH: f32 = 24.0;
const TITLE_LINE: f32 = 17.0;
const DETAIL_LINE: f32 = 15.0;

/// Decimal megabytes, as the approved card shows them (487,211,443 bytes is 487 MB).
const BYTES_PER_MEGABYTE: u64 = 1_000_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum InstallState {
    NotInstalled,
    Installing(InstallPhase),
    /// A stop was requested; the install only counts as stopped once it has actually returned.
    Cancelling,
    Failed(FailureCause),
    Incomplete,
    /// The model location is a link, a plain file or a folder whose ownership Hull cannot confirm: left untouched.
    Blocked,
    Installed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum FailureCause {
    Network,
    DiskWrite,
    ChecksumMismatch,
    UnexpectedArchive,
    InstallerStopped,
    /// The old model folder could not be put back and was kept aside: nothing was deleted.
    FolderKept,
    Other,
}

impl FailureCause {
    fn of(error: &VoiceError) -> Self {
        match error {
            VoiceError::Download(_) => Self::Network,
            VoiceError::Io(_) => Self::DiskWrite,
            VoiceError::ChecksumMismatch => Self::ChecksumMismatch,
            VoiceError::InvalidArchive => Self::UnexpectedArchive,
            VoiceError::Worker(_) => Self::InstallerStopped,
            VoiceError::FolderKept(_) => Self::FolderKept,
            _ => Self::Other,
        }
    }

    /// The first and last causes use the approved card copy; the others say what actually went wrong in
    /// the same plain form, broad enough to be true for every case the error type covers (`Io` is any
    /// read, write or permission failure; `ChecksumMismatch` is the size or hash check). Fixed text only: error values can carry local paths and are only logged.
    fn status(self) -> &'static str {
        match self {
            Self::Network => "Download failed",
            _ => "Installation failed",
        }
    }

    fn detail(self) -> &'static str {
        match self {
            Self::Network => "Check your connection and try again.",
            Self::DiskWrite => {
                "Hull couldn’t access the model files. Check storage and permissions, then try again."
            }
            Self::ChecksumMismatch => "The downloaded model didn’t pass verification. Try again.",
            Self::UnexpectedArchive => {
                "The downloaded file wasn’t the expected model archive. Try again."
            }
            Self::InstallerStopped => "The installer stopped unexpectedly. Try again.",
            Self::FolderKept => {
                "Hull couldn’t put the old model folder back. Nothing was deleted: it was kept in Hull’s voice folder."
            }
            Self::Other => "Couldn’t install the model. Try again.",
        }
    }
}

pub(super) struct VoiceInstall {
    artifact_root: PathBuf,
    executor: Handle,
    state: InstallState,
    cancellation: Option<CancellationToken>,
    task: Option<Task<()>>,
    /// The card itself, not a tab stop. The button keeps its focus handle to itself, so focus is put
    /// back by focusing the card and moving on to the next tab stop, which is the button.
    focus_anchor: FocusHandle,
    /// Set when Cancel was used from the keyboard: the next render that draws the button puts focus back.
    pub(super) restore_focus: bool,
}

/// Where the card stands from what is on disk. Only a folder Hull can show it wrote is offered for
/// replacement, and only when the person presses Download again, never on render; any other folder is
/// shown as left untouched from the start.
fn state_on_disk(artifact_root: &std::path::Path) -> InstallState {
    if hull_voice::model_installed(artifact_root) {
        return InstallState::Installed;
    }
    match hull_voice::model_state(artifact_root) {
        None => InstallState::NotInstalled,
        Some(hull_voice::ModelState::IncompleteManaged) => InstallState::Incomplete,
        Some(_) => InstallState::Blocked,
    }
}

impl VoiceInstall {
    pub(super) fn new(artifact_root: PathBuf, executor: Handle, cx: &mut Context<Self>) -> Self {
        let state = state_on_disk(&artifact_root);
        Self {
            artifact_root,
            executor,
            state,
            cancellation: None,
            task: None,
            focus_anchor: cx.focus_handle(),
            restore_focus: false,
        }
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if !matches!(
            self.state,
            InstallState::NotInstalled | InstallState::Incomplete | InstallState::Failed(_)
        ) {
            return;
        }
        let cancellation = CancellationToken::new();
        let (progress, mut phases) = watch::channel(InstallPhase::Downloading { bytes: 0 });
        let root = self.artifact_root.clone();
        let token = cancellation.clone();
        let mut job = self.executor.spawn(async move {
            hull_voice::install_voice_model(&root, token, Some(&progress)).await
        });
        self.cancellation = Some(cancellation);
        self.state = InstallState::Installing(InstallPhase::Downloading { bytes: 0 });
        self.task = Some(cx.spawn(async move |this, cx| {
            let outcome = loop {
                // Reduced to an owned value first so the pending `changed()` borrow ends here.
                let finished = match futures_util::future::select(
                    Box::pin(phases.changed()),
                    &mut job,
                )
                .await
                {
                    futures_util::future::Either::Left((Ok(()), _)) => None,
                    futures_util::future::Either::Left((Err(_), _)) => Some(None),
                    futures_util::future::Either::Right((outcome, _)) => Some(Some(outcome)),
                };
                match finished {
                    None => {
                        let phase = *phases.borrow_and_update();
                        this.update(cx, |this, cx| this.show_phase(phase, cx)).ok();
                    }
                    Some(Some(outcome)) => break outcome,
                    // The sender is gone, so the install future is done or about to be.
                    Some(None) => break (&mut job).await,
                }
            };
            this.update(cx, |this, cx| this.finish(&outcome, cx)).ok();
        }));
        cx.notify();
    }

    /// The one action on the card: stop while installing, otherwise start (or try again).
    fn activate(&mut self, window: &Window, cx: &mut Context<Self>) {
        if matches!(self.state, InstallState::Installing(_)) {
            self.cancel(window, cx);
        } else {
            self.start(cx);
        }
    }

    fn show_phase(&mut self, phase: InstallPhase, cx: &mut Context<Self>) {
        if matches!(self.state, InstallState::Installing(_)) {
            self.state = InstallState::Installing(phase);
            cx.notify();
        }
    }

    fn cancel(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some(cancellation) = &self.cancellation {
            cancellation.cancel();
            // The button goes away while cancelling; keyboard focus on the card is put back afterwards.
            self.restore_focus = self.focus_anchor.contains_focused(window, cx);
            self.state = InstallState::Cancelling;
            cx.notify();
        }
    }

    fn finish(
        &mut self,
        outcome: &Result<Result<bool, VoiceError>, tokio::task::JoinError>,
        cx: &mut Context<Self>,
    ) {
        self.cancellation = None;
        self.state = match outcome {
            Ok(Ok(_)) => InstallState::Installed,
            // A stop is not an error: the card goes back to where it began, which is what is on disk
            // (a stopped replacement leaves the incomplete model exactly as it was).
            Ok(Err(VoiceError::Cancelled)) => state_on_disk(&self.artifact_root),
            Ok(Err(VoiceError::IncompleteInstallation)) => InstallState::Blocked,
            // Only the classification is logged: error values can carry local paths, request URLs or
            // a panic payload, none of which belong in a log.
            Ok(Err(error)) => {
                let cause = FailureCause::of(error);
                tracing::warn!(?cause, "voice model install failed");
                InstallState::Failed(cause)
            }
            Err(error) => {
                tracing::warn!(
                    panicked = error.is_panic(),
                    "voice model installer task ended abnormally"
                );
                InstallState::Failed(FailureCause::InstallerStopped)
            }
        };
        cx.notify();
    }

    /// Status line, detail line and the action button's label, from the approved card states.
    fn copy(&self) -> (&'static str, String, Option<&'static str>) {
        match self.state {
            InstallState::NotInstalled => (
                "Not installed",
                "487 MB download · NVIDIA · CC BY 4.0".into(),
                Some("Download voice model"),
            ),
            InstallState::Installing(InstallPhase::Downloading { bytes }) => (
                "Downloading",
                format!(
                    "{} of {} MB",
                    bytes / BYTES_PER_MEGABYTE,
                    MODEL_DOWNLOAD_BYTES / BYTES_PER_MEGABYTE
                ),
                Some("Cancel"),
            ),
            InstallState::Installing(InstallPhase::Verifying) => (
                "Preparing voice model",
                "Verifying and installing…".into(),
                Some("Cancel"),
            ),
            InstallState::Cancelling => ("Cancelling…", "Stopping safely…".into(), None),
            InstallState::Failed(cause) => {
                (cause.status(), cause.detail().into(), Some("Try again"))
            }
            InstallState::Incomplete => (
                "Model incomplete",
                "The voice model folder is empty or incomplete. Downloading again replaces it.".into(),
                Some("Download again"),
            ),
            InstallState::Blocked => (
                "Model folder left untouched",
                "Hull could not confirm it can safely replace this folder. Move it away, then reopen this page.".into(),
                None,
            ),
            InstallState::Installed => (
                "Ready to use",
                "Installed · NVIDIA · CC BY 4.0".into(),
                None,
            ),
        }
    }
}

impl Render for VoiceInstall {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let theme = cx.hull_theme();
        let action = self.copy().2;
        if action.is_some() && std::mem::take(&mut self.restore_focus) {
            let anchor = self.focus_anchor.clone();
            cx.on_next_frame(window, move |_, window, cx| {
                anchor.focus(window, cx);
                window.focus_next(cx);
            });
        }
        div()
            .id("voice-model-card")
            .track_focus(&self.focus_anchor)
            .w_full()
            .rounded(px(SURFACE_RADIUS))
            .border_1()
            .border_color(theme.border)
            .p(px(CARD_INSET))
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .child(
                h_flex()
                    .gap(px(spacing::MD))
                    .items_center()
                    .child(
                        div()
                            .size(px(ICON_TILE))
                            .flex_shrink_0()
                            .rounded(px(SURFACE_RADIUS))
                            .bg(theme.raised)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                Icon::new(gpui_kit::assets::IconName::Bird).size(px(ICON_GLYPH)),
                            ),
                    )
                    .child(self.render_text(cx))
                    .when_some(action, |row, label| {
                        row.child(
                            Button::new(ACTION_ID)
                                .label(label)
                                .small()
                                .outline()
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.activate(window, cx)),
                                ),
                        )
                    }),
            )
            .children(
                self.download_fraction()
                    .map(|fraction| download_bar(fraction, cx)),
            )
    }
}

impl VoiceInstall {
    /// Title, status and detail lines. The status line is announced; the spinner only marks the
    /// phases that have no amount to show.
    fn render_text(&self, cx: &gpui::App) -> impl gpui::IntoElement {
        let theme = cx.hull_theme();
        let (status, detail, _) = self.copy();
        let in_flight = matches!(
            self.state,
            InstallState::Installing(InstallPhase::Verifying) | InstallState::Cancelling
        );
        div()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .child(
                div()
                    .line_height(px(TITLE_LINE))
                    .text_size(px(BODY_SIZE))
                    .child("Parakeet v3"),
            )
            .child(
                div()
                    .id("voice-model-status")
                    .role(gpui::Role::Status)
                    .line_height(px(DETAIL_LINE))
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(status),
            )
            .child(
                h_flex()
                    .gap(px(spacing::XS))
                    .line_height(px(DETAIL_LINE))
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .when(in_flight, |row| {
                        row.child(crate::hull_spinner::hull_spinner(16.0, true, cx))
                    })
                    .child(detail),
            )
    }

    fn download_fraction(&self) -> Option<f32> {
        match self.state {
            InstallState::Installing(InstallPhase::Downloading { bytes }) => {
                Some((bytes as f32 / MODEL_DOWNLOAD_BYTES as f32).clamp(0.0, 1.0))
            }
            _ => None,
        }
    }
}

fn download_bar(fraction: f32, cx: &gpui::App) -> impl gpui::IntoElement {
    let theme = cx.hull_theme();
    div()
        .w_full()
        .h(px(spacing::XXS))
        .rounded(px(spacing::XXS))
        .bg(theme.border)
        .child(
            div()
                .h_full()
                .w(gpui::relative(fraction))
                .rounded(px(spacing::XXS))
                .bg(theme.text),
        )
}

#[cfg(test)]
mod tests {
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
        let (view, window) = test_cx.add_window_view(|_, cx| VoiceInstall::new(root, handle, cx));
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
    async fn a_complete_model_shows_ready_and_offers_no_action(test_cx: &mut gpui::TestAppContext) {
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
        assert!(
            !labels(window)
                .iter()
                .any(|label| label.contains("Download"))
        );
    }

    #[gpui::test]
    async fn tab_reaches_download_and_cancelling_is_not_an_error(
        test_cx: &mut gpui::TestAppContext,
    ) {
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
    async fn each_failure_cause_says_what_went_wrong(test_cx: &mut gpui::TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let (view, window, _runtime) = card(test_cx, root.path().to_path_buf());
        let failures = [
            VoiceError::Io(std::io::Error::other("disk is full at /private/path")),
            VoiceError::ChecksumMismatch,
            VoiceError::InvalidArchive,
        ];
        let mut shown = Vec::new();
        for failure in failures {
            window.update(|_, cx| {
                view.update(cx, |view, cx| view.finish(&Ok(Err(failure)), cx));
                let (status, detail, action) = view.read(cx).copy();
                assert_eq!(action, Some("Try again"));
                assert!(!detail.contains("/private"), "local paths are never shown");
                shown.push(format!("{status}: {detail}"));
            });
        }
        let distinct: std::collections::HashSet<_> = shown.iter().collect();
        assert_eq!(distinct.len(), shown.len(), "{shown:?}");
        assert!(
            shown
                .iter()
                .all(|text| !text.contains("Couldn’t install the model"))
        );
    }

    #[derive(Clone, Default)]
    struct Captured(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for Captured {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[gpui::test]
    async fn a_failed_install_logs_its_kind_but_never_the_error_text(
        test_cx: &mut gpui::TestAppContext,
    ) {
        let root = tempfile::tempdir().unwrap();
        let (view, window, _runtime) = card(test_cx, root.path().to_path_buf());
        let captured = Captured::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer({
                let captured = captured.clone();
                move || captured.clone()
            })
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            window.update(|_, cx| {
                let error = VoiceError::Io(std::io::Error::other("denied at /private/secret/path"));
                view.update(cx, |view, cx| view.finish(&Ok(Err(error)), cx));
            });
        });
        let log = String::from_utf8(captured.0.lock().unwrap().clone()).unwrap();
        assert!(log.contains("DiskWrite"), "the cause is logged: {log}");
        assert!(
            !log.contains("/private") && !log.contains("denied"),
            "{log}"
        );
    }

    #[gpui::test]
    async fn focus_returns_to_the_button_after_a_cancelled_install(
        test_cx: &mut gpui::TestAppContext,
    ) {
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
        window.update(|window, cx| view.update(cx, |view, cx| view.cancel(window, cx)));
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

    #[gpui::test]
    async fn a_pointer_cancel_does_not_pull_focus_onto_the_button(
        test_cx: &mut gpui::TestAppContext,
    ) {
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
        // Nothing in the card has keyboard focus, as after a mouse click on Cancel.
        window.update(|window, cx| view.update(cx, |view, cx| view.cancel(window, cx)));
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
}
