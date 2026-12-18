use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

use crate::toast_stack::ToastWindowExt as _;
use gpui::{
    AppContext, ClipboardEntry, ClipboardItem, Context, InteractiveElement, IntoElement,
    ParentElement, PathPromptOptions, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_kit::TestSupportExt as _;

use crate::runtime_data::{AttachmentContent, PendingAttachment};

use super::SeatView;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AttachmentError {
    FileTooLarge,
    ImageTooLarge,
    ReadFailed,
}

impl AttachmentError {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::FileTooLarge => "over 5 MiB",
            Self::ImageTooLarge => "over 32 MiB",
            Self::ReadFailed => "unreadable",
        }
    }
}

/// A file that could not be attached, named by its safe display name.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct AttachmentFailure {
    name: String,
    error: AttachmentError,
}

/// One line listing the failed files, or `None` when every file attached.
pub(crate) fn failure_message<'a>(
    failures: impl IntoIterator<Item = &'a AttachmentFailure>,
) -> Option<String> {
    let lines = failures
        .into_iter()
        .map(|failure| format!("{}: {}", failure.name, failure.error.message()))
        .collect::<Vec<_>>();
    (!lines.is_empty()).then(|| lines.join(" · "))
}

pub(crate) fn read_attachment(path: &Path) -> Result<PendingAttachment, AttachmentError> {
    let file = File::open(path).map_err(|_| AttachmentError::ReadFailed)?;
    if !file
        .metadata()
        .map_err(|_| AttachmentError::ReadFailed)?
        .is_file()
    {
        return Err(AttachmentError::ReadFailed);
    }
    let mut bytes = Vec::new();
    file.take(hull_runtime::MAX_IMAGE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| AttachmentError::ReadFailed)?;
    classify(safe_basename(path), bytes)
}

/// The file picker every attach control opens.
pub(crate) fn attachment_prompt_options() -> PathPromptOptions {
    PathPromptOptions {
        files: true,
        directories: false,
        multiple: true,
        prompt: Some("PNG and JPEG up to 32 MiB, other files up to 5 MiB.".into()),
    }
}

/// Reads `paths` off the UI thread and returns them after the already-read `results`.
pub(crate) async fn read_attachments(
    background: gpui::BackgroundExecutor,
    paths: Vec<PathBuf>,
    mut results: Vec<Result<PendingAttachment, AttachmentFailure>>,
) -> Vec<Result<PendingAttachment, AttachmentFailure>> {
    results.extend(background.spawn(async move { read_paths(&paths) }).await);
    results
}

fn read_paths(paths: &[PathBuf]) -> Vec<Result<PendingAttachment, AttachmentFailure>> {
    paths
        .iter()
        .map(|path| {
            read_attachment(path).map_err(|error| AttachmentFailure {
                name: safe_basename(path),
                error,
            })
        })
        .collect()
}

/// An image when the bytes are a PNG or JPEG, up to 32 MiB; otherwise a file, up to 5 MiB.
fn classify(display_name: String, bytes: Vec<u8>) -> Result<PendingAttachment, AttachmentError> {
    let media_type = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else {
        None
    };
    match media_type {
        Some(_) if bytes.len() > hull_runtime::MAX_IMAGE_BYTES => {
            return Err(AttachmentError::ImageTooLarge);
        }
        None if bytes.len() > hull_runtime::MAX_FILE_BYTES => {
            return Err(AttachmentError::FileTooLarge);
        }
        _ => {}
    }
    let contents = if let Some(media_type) = media_type {
        AttachmentContent::Image {
            media_type: media_type.to_owned(),
            bytes: bytes.into(),
        }
    } else {
        AttachmentContent::File(bytes.into())
    };
    Ok(PendingAttachment {
        display_name,
        contents,
    })
}

/// What a paste attaches: raw image data as "Pasted image.png" now, and copied files by path for
/// the caller to read off the UI thread.
pub(crate) fn pasted_attachments(
    item: &ClipboardItem,
) -> (
    Vec<Result<PendingAttachment, AttachmentFailure>>,
    Vec<PathBuf>,
) {
    let mut results = Vec::new();
    let mut paths = Vec::new();
    for entry in item.entries() {
        match entry {
            ClipboardEntry::Image(image) => {
                let result = classify("Pasted image.png".to_owned(), image.bytes.clone());
                // A format other than PNG or JPEG would be sent as a file under an image name.
                results.push(
                    match result {
                        Ok(PendingAttachment {
                            contents: AttachmentContent::File(_),
                            ..
                        }) => Err(AttachmentError::ReadFailed),
                        result => result,
                    }
                    .map_err(|error| AttachmentFailure {
                        name: "Pasted image.png".to_owned(),
                        error,
                    }),
                );
            }
            ClipboardEntry::ExternalPaths(external) => paths.extend_from_slice(external.paths()),
            ClipboardEntry::String(_) => {}
        }
    }
    (results, paths)
}

fn safe_basename(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "selected file".to_owned());
    let safe = crate::format::without_control_and_bidi(&name);
    let safe = safe.trim();
    if safe.is_empty() {
        "selected file".to_owned()
    } else {
        safe.to_owned()
    }
}

impl SeatView {
    pub(super) fn select_attachment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.active || self.attachment_task.is_some() || self.composer_sending {
            return;
        }
        window.remove_toast1::<Self>(("attachment", cx.entity_id()), cx);
        let window_handle = window.window_handle();
        let options = attachment_prompt_options();
        #[cfg(feature = "offscreen-capture")]
        let capture_path = self
            .data
            .data_dir()
            .filter(|root| crate::offscreen_capture::is_marked_scratch(root))
            .map(|root| root.join(format!("hull-missing-{}", uuid::Uuid::now_v7())));
        #[cfg(feature = "offscreen-capture")]
        let response = if cx
            .try_global::<crate::offscreen_capture::CaptureScenario>()
            .is_some_and(|scenario| scenario.attachment_read_error)
        {
            None
        } else {
            Some(cx.prompt_for_paths(options))
        };
        #[cfg(not(feature = "offscreen-capture"))]
        let response = cx.prompt_for_paths(options);
        let background = cx.background_executor().clone();
        let target = self.target;
        self.attachment_task = Some(cx.spawn(async move |this, cx| {
            #[cfg(feature = "offscreen-capture")]
            let response = match response {
                Some(response) => response.await,
                None => {
                    let path = capture_path.filter(|path| {
                        std::fs::symlink_metadata(path)
                            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
                    });
                    Ok(Ok(path.map(|path| vec![path])))
                }
            };
            #[cfg(not(feature = "offscreen-capture"))]
            let response = response.await;
            let paths = match response {
                Ok(Ok(Some(paths))) => paths,
                // A failed or cancelled picker leaves the existing draft untouched.
                Ok(Ok(None)) | Ok(Err(_)) | Err(_) => Vec::new(),
            };
            if paths.is_empty() {
                // Cancellation leaves the selected file and text draft untouched.
                this.update(cx, |view, cx| {
                    if view.target == target {
                        view.attachment_task = None;
                        cx.notify();
                    }
                })
                .ok();
                return;
            }
            let results = read_attachments(background, paths, Vec::new()).await;
            // The view may have been retargeted or released while the file was read.
            cx.update_window(window_handle, |_, window, cx| {
                this.update(cx, |view, cx| {
                    if view.target != target {
                        return;
                    }
                    view.finish_attachment_read(results, window, cx);
                })
                .ok();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Attaches what a paste carries.
    pub(super) fn paste_attachments(
        &mut self,
        item: &ClipboardItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.active || self.attachment_task.is_some() || self.composer_sending {
            return;
        }
        window.remove_toast1::<Self>(("attachment", cx.entity_id()), cx);
        let (results, paths) = pasted_attachments(item);
        let background = cx.background_executor().clone();
        let window_handle = window.window_handle();
        let target = self.target;
        self.attachment_task = Some(cx.spawn(async move |this, cx| {
            let results = read_attachments(background, paths, results).await;
            cx.update_window(window_handle, |_, window, cx| {
                this.update(cx, |view, cx| {
                    if view.target == target {
                        view.finish_attachment_read(results, window, cx);
                    }
                })
                .ok();
            })
            .ok();
        }));
        cx.notify();
    }

    fn finish_attachment_read(
        &mut self,
        results: Vec<Result<PendingAttachment, AttachmentFailure>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.attachment_task = None;
        let mut failures = Vec::new();
        let attachments = results
            .into_iter()
            .filter_map(|result| result.map_err(|failed| failures.push(failed)).ok())
            .map(Arc::new);
        self.data.composer_attachments().add(
            self.target.project,
            self.target.seat,
            attachments.collect::<Vec<_>>(),
            self.schedule_selected,
        );
        // The files that could be read stay attached; each failure names its file and reason.
        if let Some(message) = failure_message(&failures) {
            let note = crate::toast_stack::Notice::error()
                .id1::<Self>(("attachment", cx.entity_id()))
                .with_dismiss("attachment-error-dismiss")
                .content(move || {
                    let detail = message.clone();
                    div()
                        .id("attachment-error-message")
                        .tooltip(move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(detail.clone()).build(window, cx)
                        })
                        .role(gpui::Role::Status)
                        .aria_label(message.clone())
                        .text_size(px(crate::theme::BODY_SIZE))
                        .child(message.clone())
                        .test_support()
                        .into_any_element()
                });
            window.push_toast(note, cx);
        }
        cx.notify();
    }

    pub(super) fn remove_attachment(
        &mut self,
        attachment: &std::sync::Arc<PendingAttachment>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.attachment_task.is_some() || self.composer_sending {
            return;
        }
        if !self.data.composer_attachments().remove(
            self.target.project,
            self.target.seat,
            std::slice::from_ref(attachment),
        ) {
            return;
        }
        if self.schedule_selected
            && self.editor.read(cx).value().is_empty()
            && self
                .data
                .composer_attachments()
                .get(self.target.project, self.target.seat)
                .is_empty()
        {
            self.schedule_selected = false;
            let lead = self.project_lead == Some(true);
            self.composer.update(cx, |composer, cx| {
                composer.set_schedule_available(lead, false, cx)
            });
        }
        self.composer.update(cx, |composer, cx| {
            composer.focus_attachment_button(window, cx)
        });
        cx.notify();
    }
}

#[cfg(test)]
mod tests;
