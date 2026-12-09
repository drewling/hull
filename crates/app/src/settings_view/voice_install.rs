//! The Voice page's model card. One explicit click starts the install; nothing downloads on its own.

use gpui::{
    AnyWindowHandle, Context, FocusHandle, InteractiveElement as _, Render, Task, Window, div,
    prelude::*, px,
};
use gpui_component::{Icon, h_flex};
use gpui_kit::TestSupportExt as _;
use hull_voice::{InstallPhase, MODEL_DOWNLOAD_BYTES, VoiceError};
use std::{path::PathBuf, sync::Arc};
use tokio::{runtime::Handle, sync::watch};
use tokio_util::sync::CancellationToken;

use crate::theme::{ActiveHullTheme as _, LARGE_BODY_SIZE, META_SIZE, SURFACE_RADIUS, spacing};
use crate::toast_stack::{Notice, ToastWindowExt as _};

/// The action button's id. Its focus handle is the button's own, found again under this id.
const ACTION_ID: &str = "voice-model-action";

/// Card geometry from the approved frames: 20px inset, a 36px icon tile with a 24px glyph, and text
/// lines of 17px (title) and 15px (status and detail).
const CARD_INSET: f32 = 20.0;
const CARD_BORDER: f32 = 1.0;
const CARD_MIN_HEIGHT: f32 = 102.0;
const TEXT_GAP: f32 = 7.0;
const ICON_TILE: f32 = 36.0;
const ICON_GLYPH: f32 = 24.0;
const TITLE_LINE: f32 = 17.0;
const DETAIL_LINE: f32 = 15.0;
const PROGRESS_WIDTH: f32 = 380.0;

/// Decimal megabytes, as the approved card shows them (487,211,443 bytes is 487 MB).
const BYTES_PER_MEGABYTE: u64 = 1_000_000;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum InstallState {
    NotInstalled,
    Installing(InstallPhase),
    /// A stop was requested; the install only counts as stopped once it has actually returned.
    Cancelling,
    Failed(Arc<()>, &'static str),
    FolderKept(PathBuf),
    Incomplete,
    /// The model location is a link, a plain file or a folder whose ownership Hull cannot confirm: left untouched.
    Blocked,
    Installed,
}

pub(super) struct VoiceInstall {
    artifact_root: PathBuf,
    executor: Handle,
    state: InstallState,
    window: AnyWindowHandle,
    active: Option<Arc<()>>,
    failure_dismissed: bool,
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
    pub(super) fn new(
        artifact_root: PathBuf,
        executor: Handle,
        window: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = state_on_disk(&artifact_root);
        #[cfg(feature = "offscreen-capture")]
        let state = artifact_root
            .parent()
            .filter(|root| {
                cx.try_global::<crate::offscreen_capture::CaptureScenario>()
                    .is_some()
                    && crate::offscreen_capture::is_marked_scratch(root)
            })
            .and_then(|root| {
                match std::fs::read(root.join(".hull-capture-voice-progress")).as_deref() {
                    Ok(b"") => Some(InstallState::Installing(InstallPhase::Downloading {
                        bytes: 212_000_000,
                    })),
                    Ok(b"verifying") => Some(InstallState::Installing(InstallPhase::Verifying)),
                    Ok(b"cancelling") => Some(InstallState::Cancelling),
                    Ok(b"failed") => Some(InstallState::Failed(Arc::new(()), "Not installed")),
                    _ => None,
                }
            })
            .unwrap_or(state);
        Self {
            artifact_root,
            executor,
            state,
            window,
            active: None,
            failure_dismissed: false,
            cancellation: None,
            task: None,
            focus_anchor: cx.focus_handle(),
            restore_focus: false,
        }
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if !matches!(
            self.state,
            InstallState::NotInstalled | InstallState::Incomplete | InstallState::Failed(..)
        ) {
            return;
        }
        let retrying = matches!(self.state, InstallState::Failed(..));
        let cancellation = CancellationToken::new();
        let (progress, mut phases) = watch::channel(InstallPhase::Downloading { bytes: 0 });
        let root = self.artifact_root.clone();
        let token = cancellation.clone();
        let mut job = self.executor.spawn(async move {
            hull_voice::install_voice_model(&root, token, Some(&progress)).await
        });
        self.cancellation = Some(cancellation);
        self.state = InstallState::Installing(InstallPhase::Downloading { bytes: 0 });
        if retrying {
            self.sync_failure_toast(cx);
        }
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

    fn activate(
        &mut self,
        (rendered_state, rendered_visit): (&InstallState, Option<&Arc<()>>),
        cancellation: Option<&CancellationToken>,
        keyboard: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(rendered_state, InstallState::Installing(_)) {
            if let Some(token) = cancellation.filter(|token| !token.is_cancelled())
                && matches!(self.state, InstallState::Installing(_))
            {
                self.cancel(token, keyboard, window, cx);
            }
        } else if match (rendered_state, &self.state) {
            (InstallState::Failed(rendered, _), InstallState::Failed(current, _)) => {
                self.failure_dismissed
                    && self
                        .active
                        .as_ref()
                        .zip(rendered_visit)
                        .is_some_and(|(active, visit)| Arc::ptr_eq(active, visit))
                    && Arc::ptr_eq(rendered, current)
            }
            (InstallState::Failed(..), _) | (_, InstallState::Failed(..)) => false,
            (rendered, current) => rendered == current,
        } {
            self.start(cx);
        }
    }

    fn show_phase(&mut self, phase: InstallPhase, cx: &mut Context<Self>) {
        if matches!(self.state, InstallState::Installing(_)) {
            self.state = InstallState::Installing(phase);
            cx.notify();
        }
    }

    fn cancel(
        &mut self,
        cancellation: &CancellationToken,
        keyboard: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cancellation.cancel();
        self.restore_focus = keyboard && self.focus_anchor.contains_focused(window, cx);
        if self.restore_focus {
            self.focus_anchor.focus(window, cx);
        }
        self.state = InstallState::Cancelling;
        cx.notify();
    }

    fn finish(
        &mut self,
        outcome: &Result<Result<bool, VoiceError>, tokio::task::JoinError>,
        cx: &mut Context<Self>,
    ) {
        if let Some(cancellation) = self.cancellation.take() {
            cancellation.cancel();
        }
        self.state = match outcome {
            Ok(Ok(_)) => InstallState::Installed,
            // A stop is not an error: the card goes back to where it began, which is what is on disk
            // (a stopped replacement leaves the incomplete model exactly as it was).
            Ok(Err(VoiceError::Cancelled)) => state_on_disk(&self.artifact_root),
            Ok(Err(VoiceError::IncompleteInstallation)) => InstallState::Blocked,
            Ok(Err(VoiceError::FolderKept(path))) => InstallState::FolderKept(path.clone()),
            // Error values can carry local paths or request URLs, so do not log them.
            Ok(Err(_)) => {
                tracing::warn!("voice model install failed");
                self.failed_state()
            }
            Err(error) => {
                tracing::warn!(
                    panicked = error.is_panic(),
                    "voice model installer task ended abnormally"
                );
                self.failed_state()
            }
        };
        self.failure_dismissed = false;
        if matches!(self.state, InstallState::Failed(..)) {
            self.sync_failure_toast(cx);
        }
        cx.notify();
    }

    fn failed_state(&self) -> InstallState {
        use hull_voice::ModelState;
        let status = if hull_voice::model_installed(&self.artifact_root) {
            "Model files present"
        } else {
            match hull_voice::model_state(&self.artifact_root) {
                None => "Not installed",
                Some(ModelState::IncompleteManaged) => "Installation incomplete",
                Some(ModelState::Foreign) => "Model folder unavailable",
                Some(ModelState::Complete) => "Model files present",
            }
        };
        InstallState::Failed(Arc::new(()), status)
    }

    pub(super) fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if active != self.active.is_some() {
            self.active = active.then(|| Arc::new(()));
            if active
                && matches!(
                    self.state,
                    InstallState::NotInstalled
                        | InstallState::Incomplete
                        | InstallState::Blocked
                        | InstallState::Installed
                )
            {
                self.state = state_on_disk(&self.artifact_root);
                cx.notify();
            }
            if matches!(self.state, InstallState::Failed(..)) {
                self.sync_failure_toast(cx);
            }
        }
    }

    fn sync_failure_toast(&self, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        let handle = self.window;
        cx.defer(move |cx| {
            drop(handle.update(cx, |_, window, cx| {
                drop(view.update(cx, |view, cx| view.show_failure_toast(window, cx)));
            }));
        });
    }

    fn is_displayed_failure(&self, page: &Arc<()>, failure: &Arc<()>) -> bool {
        !self.failure_dismissed
            && self
                .active
                .as_ref()
                .is_some_and(|active| Arc::ptr_eq(active, page))
            && matches!(&self.state, InstallState::Failed(current, _) if Arc::ptr_eq(current, failure))
    }

    fn show_failure_toast(&self, window: &Window, cx: &mut Context<Self>) {
        let key = ("voice-install-failure", cx.entity_id());
        let (Some(page), InstallState::Failed(failure, _), false) =
            (&self.active, &self.state, self.failure_dismissed)
        else {
            window.remove_toast1::<Self>(key, cx);
            return;
        };
        let view = cx.weak_entity();
        let dismiss_view = view.clone();
        let (page, failure) = (page.clone(), failure.clone());
        let (dismiss_page, dismiss_failure) = (page.clone(), failure.clone());
        window.push_toast(
            Notice::error()
                .id1::<Self>(key)
                .message("Couldn’t install voice model.")
                .with_dismiss("dismiss-voice-install-failure")
                .on_dismiss(move |_, cx| {
                    drop(dismiss_view.update(cx, |view, cx| {
                        if view.is_displayed_failure(&dismiss_page, &dismiss_failure) {
                            view.failure_dismissed = true;
                            cx.notify();
                        }
                    }));
                })
                .action(move |_, _| {
                    let (view, page, failure) = (view.clone(), page.clone(), failure.clone());
                    crate::theme::toast_retry("retry-voice-install-failure").on_click(
                        move |_, _, cx| {
                            drop(view.update(cx, |view, cx| {
                                if view.is_displayed_failure(&page, &failure) {
                                    view.start(cx);
                                }
                            }));
                        },
                    )
                }),
            cx,
        );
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
            InstallState::Failed(_, status) => (
                status,
                String::new(),
                self.failure_dismissed.then_some("Retry voice install"),
            ),
            InstallState::FolderKept(ref path) => (
                "Model folder kept",
                format!(
                    "Hull could not restore the previous folder. It remains at {}. Check it before trying again.",
                    super::safe_path_text(path)
                ),
                None,
            ),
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
                "Model files present",
                "NVIDIA · CC BY 4.0".into(),
                None,
            ),
        }
    }
}

impl Render for VoiceInstall {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let theme = cx.hull_theme();
        let (status, detail, action) = self.copy();
        let rendered_state = self.state.clone();
        let rendered_visit = self.active.clone();
        let cancellation = self.cancellation.clone();
        if action.is_none()
            && !self.focus_anchor.is_focused(window)
            && self.focus_anchor.contains_focused(window, cx)
            && let Some(focused) = window.focused(cx)
        {
            let anchor = self.focus_anchor.clone();
            cx.on_next_frame(window, move |this, window, cx| {
                if this.copy().2.is_none() && window.focused(cx).as_ref() == Some(&focused) {
                    anchor.focus(window, cx);
                }
            });
        }
        if action.is_some() && std::mem::take(&mut self.restore_focus) {
            let anchor = self.focus_anchor.clone();
            cx.on_next_frame(window, move |_, window, cx| {
                if anchor.is_focused(window) {
                    window.focus_next(cx);
                }
            });
        }
        let failed = matches!(rendered_state, InstallState::Failed(..));
        let progress = self.download_fraction();
        let active = matches!(rendered_state, InstallState::Installing(_));
        let detail = self.render_detail(detail, cx);
        let (inline_detail, active_detail) = if active {
            (None, detail)
        } else {
            (detail, None)
        };
        let identity = h_flex()
            .when(!active, |row| row.flex_grow_1())
            .gap(px(spacing::MD))
            .items_center()
            .child(
                div()
                    .size(px(ICON_TILE))
                    .flex_shrink_0()
                    .rounded(px(SURFACE_RADIUS + spacing::XXXS))
                    .bg(theme.surface)
                    .text_color(theme.text_muted)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Icon::new(gpui_kit::assets::IconName::Bird).size(px(ICON_GLYPH))),
            )
            .child(self.render_text(status, cx).children(inline_detail))
            .when_some(action, |row, label| {
                use crate::components::{ActionSize, ActionVariant};
                use crate::theme::WIDE_RETRY_WIDTH;
                let (variant, size) = match (failed, active) {
                    (true, _) => (ActionVariant::Primary, ActionSize::Default),
                    (false, true) => (ActionVariant::Default, ActionSize::Default),
                    (false, false) => (ActionVariant::Default, ActionSize::Small),
                };
                row.child(
                    crate::components::action_button(ACTION_ID, variant, size)
                        .when(failed, |button| button.w(px(WIDE_RETRY_WIDTH)).max_w_full())
                        .when(label == "Download voice model", |button| {
                            button.w(px(162.0)).max_w_full()
                        })
                        .when(active, |button| button.w(px(100.0)).max_w_full())
                        .label(label)
                        .on_click(cx.listener(move |this, event, window, cx| {
                            this.activate(
                                (&rendered_state, rendered_visit.as_ref()),
                                cancellation.as_ref(),
                                matches!(event, gpui::ClickEvent::Keyboard(_)),
                                window,
                                cx,
                            )
                        })),
                )
            });
        crate::components::raised_surface(theme)
            .id("voice-model-card")
            .track_focus(&self.focus_anchor)
            .w_full()
            .p(px(CARD_INSET - CARD_BORDER))
            .min_h(px(CARD_MIN_HEIGHT))
            .flex()
            .flex_col()
            .gap(px(spacing::MD))
            .child(
                div()
                    .flex_grow_1()
                    .flex()
                    .flex_col()
                    .gap(px(TEXT_GAP))
                    .child(identity)
                    .when_some(active_detail, |column, detail| {
                        column.child(
                            div()
                                .ml(px(ICON_TILE + spacing::MD))
                                .min_w_0()
                                .child(detail),
                        )
                    }),
            )
            .children(progress.map(|fraction| {
                div()
                    .ml(px(ICON_TILE + spacing::MD))
                    .pb(px(CARD_BORDER))
                    .child(download_bar(fraction, cx))
            }))
    }
}

impl VoiceInstall {
    fn render_text(&self, status: &'static str, cx: &gpui::App) -> gpui::Div {
        let theme = cx.hull_theme();
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(TEXT_GAP))
            .child(
                div()
                    .line_height(px(TITLE_LINE))
                    .text_size(px(LARGE_BODY_SIZE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Parakeet v3"),
            )
            .child(
                div()
                    .id("voice-model-status")
                    .role(gpui::Role::Status)
                    .aria_label(status)
                    .line_height(px(DETAIL_LINE))
                    .text_size(px(META_SIZE))
                    .text_color(if matches!(self.state, InstallState::Failed(..)) {
                        theme.status_error
                    } else {
                        theme.text_muted
                    })
                    .child(status)
                    .test_support(),
            )
    }

    fn render_detail(&self, detail: String, cx: &gpui::App) -> Option<gpui::Div> {
        let in_flight = matches!(
            self.state,
            InstallState::Installing(InstallPhase::Verifying) | InstallState::Cancelling
        );
        (in_flight || !detail.is_empty()).then(|| {
            h_flex()
                .gap(px(spacing::XS))
                .line_height(px(DETAIL_LINE))
                .text_size(px(META_SIZE))
                .text_color(cx.hull_theme().text_muted)
                .when(in_flight, |row| {
                    row.child(crate::hull_spinner::hull_spinner(16.0, true, cx))
                })
                .when(!detail.is_empty(), |row| {
                    row.child(
                        div()
                            .min_w_0()
                            .id("voice-model-detail")
                            .role(gpui::Role::Label)
                            .aria_label(detail.clone())
                            .child(detail)
                            .test_support(),
                    )
                })
        })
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
    gpui_kit::base::Progress::new("voice-model-progress")
        .accessibility_label("Voice model download")
        .value(fraction * 100.0)
        .w_full()
        .max_w(px(PROGRESS_WIDTH))
        .h(px(spacing::XXS))
        .rounded(px(spacing::XXS))
        .bg(theme.surface)
        .child(
            div()
                .h_full()
                .w(gpui::relative(fraction))
                .rounded(px(spacing::XXS))
                .bg(theme.accent),
        )
}

#[cfg(test)]
mod tests;
