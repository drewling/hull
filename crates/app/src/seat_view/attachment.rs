use std::{fs::File, io::Read, path::Path, sync::Arc};

use gpui::{Context, PathPromptOptions, Window};

use crate::runtime_data::PendingAttachment;

use super::SeatView;

const MAX_FILE_BYTES: u64 = 64 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum AttachmentError {
    UnsupportedExtension,
    TooLarge,
    InvalidEncoding,
    ReadFailed,
}

impl AttachmentError {
    pub(super) fn message(self) -> &'static str {
        match self {
            Self::UnsupportedExtension => "Choose a .txt or .md file.",
            Self::TooLarge => "File exceeds 64 KiB. Choose a smaller file.",
            Self::InvalidEncoding => "File must be UTF-8 text.",
            Self::ReadFailed => "Couldn't read file. Try again.",
        }
    }
}

pub(super) fn read_text_file(path: &Path) -> Result<PendingAttachment, AttachmentError> {
    let supported_extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("txt") || extension.eq_ignore_ascii_case("md")
        });
    if !supported_extension {
        return Err(AttachmentError::UnsupportedExtension);
    }

    let metadata = std::fs::metadata(path).map_err(|_| AttachmentError::ReadFailed)?;
    if !metadata.is_file() {
        return Err(AttachmentError::ReadFailed);
    }
    if metadata.len() > MAX_FILE_BYTES {
        return Err(AttachmentError::TooLarge);
    }

    let file = File::open(path).map_err(|_| AttachmentError::ReadFailed)?;
    let mut bytes = Vec::with_capacity(MAX_FILE_BYTES as usize + 1);
    let mut reader = file.take(MAX_FILE_BYTES + 1);
    reader
        .read_to_end(&mut bytes)
        .map_err(|_| AttachmentError::ReadFailed)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(AttachmentError::TooLarge);
    }

    let contents = String::from_utf8(bytes).map_err(|_| AttachmentError::InvalidEncoding)?;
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
    let mut message = format!(
        "Attached text file: {}\n\n{}",
        attachment.display_name, attachment.contents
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
            prompt: Some("Attach text file".into()),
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
            let result = background.spawn(async move { read_text_file(&path) }).await;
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
