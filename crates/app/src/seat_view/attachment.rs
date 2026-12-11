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
    ImageTooLarge,
    FileTooLarge,
    ReadFailed,
    PickerFailed,
}

impl AttachmentError {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::ImageTooLarge => "Image exceeds 5 MiB.",
            Self::FileTooLarge => "File exceeds 5 MiB.",
            Self::ReadFailed => "Couldn’t read file. Try again.",
            Self::PickerFailed => "Couldn’t open the attachment picker. Try again.",
        }
    }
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
    file.take(5 * 1024 * 1024 + 1)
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
        prompt: Some(
            if cfg!(windows) {
                "Attach"
            } else {
                "Files up to 5 MiB."
            }
            .into(),
        ),
    }
}

/// Reads `paths` off the UI thread and returns them after the already-read `results`.
pub(crate) async fn read_attachments(
    background: gpui::BackgroundExecutor,
    paths: Vec<PathBuf>,
    mut results: Vec<Result<PendingAttachment, AttachmentError>>,
) -> Vec<Result<PendingAttachment, AttachmentError>> {
    results.extend(
        background
            .spawn(async move {
                paths
                    .iter()
                    .map(|path| read_attachment(path))
                    .collect::<Vec<_>>()
            })
            .await,
    );
    results
}

/// An image when the bytes are a PNG or JPEG, otherwise a file; both stop at 5 MiB.
fn classify(display_name: String, bytes: Vec<u8>) -> Result<PendingAttachment, AttachmentError> {
    let media_type = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else {
        None
    };
    let contents = if let Some(media_type) = media_type {
        if bytes.len() > 5 * 1024 * 1024 {
            return Err(AttachmentError::ImageTooLarge);
        }
        AttachmentContent::Image {
            media_type: media_type.to_owned(),
            bytes,
        }
    } else {
        if bytes.len() > 5 * 1024 * 1024 {
            return Err(AttachmentError::FileTooLarge);
        }
        AttachmentContent::File(bytes)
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
    Vec<Result<PendingAttachment, AttachmentError>>,
    Vec<PathBuf>,
) {
    let mut results = Vec::new();
    let mut paths = Vec::new();
    for entry in item.entries() {
        match entry {
            ClipboardEntry::Image(image) => {
                let result = classify("Pasted image.png".to_owned(), image.bytes.clone());
                // A format other than PNG or JPEG would be sent as a file under an image name.
                results.push(match result {
                    Ok(PendingAttachment {
                        contents: AttachmentContent::File(_),
                        ..
                    }) => Err(AttachmentError::ReadFailed),
                    result => result,
                });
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
    let safe = name
        .chars()
        .filter(|character| {
            !character.is_control()
                && !matches!(
                    character,
                    '\u{061c}'
                        | '\u{200e}'
                        | '\u{200f}'
                        | '\u{202a}'..='\u{202e}'
                        | '\u{2066}'..='\u{2069}'
                )
        })
        .collect::<String>();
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
            let results = match response {
                Ok(Ok(Some(paths))) if !paths.is_empty() => Some(
                    background
                        .spawn(
                            async move { paths.iter().map(|path| read_attachment(path)).collect() },
                        )
                        .await,
                ),
                // Cancellation leaves the selected file and text draft untouched.
                Ok(Ok(None)) | Ok(Ok(Some(_))) => None,
                // Keep picker failures visible while preserving the current draft.
                Ok(Err(_)) | Err(_) => Some(vec![Err(AttachmentError::PickerFailed)]),
            };
            let Some(results) = results else {
                this.update(cx, |view, cx| {
                    if view.target == target {
                        view.attachment_task = None;
                        cx.notify();
                    }
                })
                .ok();
                return;
            };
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
        results: Vec<Result<PendingAttachment, AttachmentError>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.attachment_task = None;
        let mut error = None;
        let attachments = results
            .into_iter()
            .filter_map(|result| result.map_err(|failed| error = error.or(Some(failed))).ok())
            .map(Arc::new);
        self.data.composer_attachments().add(
            self.target.project,
            self.target.seat,
            attachments.collect::<Vec<_>>(),
            self.schedule_selected,
        );
        // The files that could be read stay attached; the first failure says why one could not.
        if let Some(error) = error {
            let message = error.message();
            let note = crate::toast_stack::Notice::error()
                .id1::<Self>(("attachment", cx.entity_id()))
                .with_dismiss("attachment-error-dismiss")
                .content(move || {
                    div()
                        .id("attachment-error-message")
                        .role(gpui::Role::Status)
                        .aria_label(message)
                        .text_size(px(crate::theme::BODY_SIZE))
                        .child(message)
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
