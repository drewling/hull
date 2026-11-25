use std::{fs::File, io::Read, path::Path, sync::Arc};

use gpui::{Context, PathPromptOptions, Window};

use crate::runtime_data::{AttachmentContent, PendingAttachment};

use super::SeatView;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum AttachmentError {
    UnsupportedFile,
    ImageTooLarge,
    ReadFailed,
}

impl AttachmentError {
    pub(super) fn message(self) -> &'static str {
        match self {
            Self::UnsupportedFile => "Choose a UTF-8 text file or a PNG or JPEG image.",
            Self::ImageTooLarge => "Image exceeds 5 MiB. Choose a smaller image.",
            Self::ReadFailed => "Couldn't read file. Try again.",
        }
    }
}

pub(super) fn read_attachment(path: &Path) -> Result<PendingAttachment, AttachmentError> {
    let mut file = File::open(path).map_err(|_| AttachmentError::ReadFailed)?;
    if !file
        .metadata()
        .map_err(|_| AttachmentError::ReadFailed)?
        .is_file()
    {
        return Err(AttachmentError::ReadFailed);
    }
    let mut bytes = Vec::new();
    file.by_ref()
        .take(8)
        .read_to_end(&mut bytes)
        .map_err(|_| AttachmentError::ReadFailed)?;
    let media_type = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else {
        None
    };
    let contents = if let Some(media_type) = media_type {
        file.take((5 * 1024 * 1024 - 8 + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| AttachmentError::ReadFailed)?;
        if bytes.len() > 5 * 1024 * 1024 {
            return Err(AttachmentError::ImageTooLarge);
        }
        AttachmentContent::Image {
            media_type: media_type.to_owned(),
            bytes,
        }
    } else {
        file.read_to_end(&mut bytes)
            .map_err(|_| AttachmentError::ReadFailed)?;
        let text = String::from_utf8(bytes).map_err(|_| AttachmentError::UnsupportedFile)?;
        AttachmentContent::Text(text)
    };
    let display_name = safe_basename(path);
    Ok(PendingAttachment {
        display_name,
        contents,
    })
}

pub(super) fn message_with_attachment(
    text: &str,
    attachment: Option<&PendingAttachment>,
) -> String {
    let text = text.trim();
    let Some(attachment) = attachment else {
        return text.to_owned();
    };
    let AttachmentContent::Text(contents) = &attachment.contents else {
        return text.to_owned();
    };
    let mut message = format!(
        "Attached text file: {}\n\n{}",
        attachment.display_name, contents
    );
    if !text.is_empty() {
        message.push_str("\n\nUser message:\n");
        message.push_str(text);
    }
    message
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
    pub(super) fn select_attachment(&mut self, cx: &mut Context<Self>) {
        if self.attachment_task.is_some() || self.composer_sending {
            return;
        }
        self.attachment_error = None;
        self.attachment_error_retry = false;
        let response = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Attach text or PNG/JPEG (images up to 5 MiB)".into()),
        });
        let background = cx.background_executor().clone();
        let target = self.target;
        self.attachment_task = Some(cx.spawn(async move |this, cx| {
            let path = match response.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Ok(None)) => None,
                Ok(Err(_)) | Err(_) => {
                    // Never display platform error text because it may contain a local path.
                    this.update(cx, |view, cx| {
                        if view.target == target {
                            view.attachment_task = None;
                            view.attachment_error =
                                Some("Couldn’t open the file picker.".to_owned());
                            view.attachment_error_retry = true;
                            cx.notify();
                        }
                    })
                    .ok();
                    return;
                }
            };
            let Some(path) = path else {
                // Cancellation leaves the selected file and text draft untouched.
                this.update(cx, |view, cx| {
                    if view.target == target {
                        view.attachment_task = None;
                        cx.notify();
                    }
                })
                .ok();
                return;
            };
            let result = background
                .spawn(async move { read_attachment(&path) })
                .await;
            // The view may have been retargeted or released while the file was read.
            this.update(cx, |view, cx| {
                if view.target != target {
                    return;
                }
                view.finish_attachment_read(result, cx);
            })
            .ok();
        }));
        cx.notify();
    }

    fn finish_attachment_read(
        &mut self,
        result: Result<PendingAttachment, AttachmentError>,
        cx: &mut Context<Self>,
    ) {
        self.attachment_task = None;
        match result {
            Ok(attachment) => {
                let attachment = Arc::new(attachment);
                self.data.composer_attachments().set(
                    self.target.project,
                    self.target.seat,
                    attachment.clone(),
                );
                self.attachment = Some(attachment);
                self.attachment_error = None;
                self.attachment_error_retry = false;
            }
            Err(error) => {
                self.attachment_error = Some(error.message().to_owned());
                self.attachment_error_retry = false;
            }
        }
        cx.notify();
    }

    pub(super) fn remove_attachment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.attachment_task.is_some() || self.composer_sending {
            return;
        }
        self.data
            .composer_attachments()
            .remove(self.target.project, self.target.seat);
        self.attachment = None;
        self.attachment_error = None;
        self.attachment_error_retry = false;
        self.composer.update(cx, |composer, cx| {
            composer.focus_attachment_button(window, cx)
        });
        cx.notify();
    }
}

#[cfg(test)]
mod tests;
