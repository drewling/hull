use std::{fs::File, io::Read, path::Path, rc::Rc, sync::Arc};

use crate::toast_stack::ToastWindowExt as _;
use gpui::{
    AppContext, Context, InteractiveElement, IntoElement, ParentElement, PathPromptOptions,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_kit::TestSupportExt as _;

use crate::runtime_data::{AttachmentContent, PendingAttachment};

use super::SeatView;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum AttachmentError {
    ImageTooLarge,
    FileTooLarge,
    ReadFailed,
}

impl AttachmentError {
    pub(super) fn message(self) -> &'static str {
        match self {
            Self::ImageTooLarge => "Image exceeds 5 MiB. Choose a smaller image.",
            Self::FileTooLarge => "File exceeds 5 MiB. Choose a smaller file.",
            Self::ReadFailed => "Couldn’t read file. Try again.",
        }
    }
}

pub(super) fn read_attachment(path: &Path) -> Result<PendingAttachment, AttachmentError> {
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
    let display_name = safe_basename(path);
    Ok(PendingAttachment {
        display_name,
        contents,
    })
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
        self.attachment_retry = None;
        window.remove_toast1::<Self>(("attachment", cx.entity_id()), cx);
        let window_handle = window.window_handle();
        let options = PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Files up to 5 MiB.".into()),
        };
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
            let path = match response {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Ok(None)) => None,
                Ok(Err(_)) | Err(_) => {
                    // Never display platform error text because it may contain a local path.
                    cx.update_window(window_handle, |_, window, cx| {
                        this.update(cx, |view, cx| {
                            if view.target == target {
                                view.attachment_task = None;
                                view.attachment_error_toast(
                                    "Couldn’t open the file picker.",
                                    true,
                                    window,
                                    cx,
                                );
                                cx.notify();
                            }
                        })
                        .ok();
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
            cx.update_window(window_handle, |_, window, cx| {
                this.update(cx, |view, cx| {
                    if view.target != target {
                        return;
                    }
                    view.finish_attachment_read(result, window, cx);
                })
                .ok();
            })
            .ok();
        }));
        cx.notify();
    }

    fn finish_attachment_read(
        &mut self,
        result: Result<PendingAttachment, AttachmentError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.attachment_task = None;
        match result {
            Ok(attachment) => {
                self.data.composer_attachments().set(
                    self.target.project,
                    self.target.seat,
                    Arc::new(attachment),
                    self.schedule_selected,
                );
            }
            Err(error) => self.attachment_error_toast(error.message(), false, window, cx),
        }
        cx.notify();
    }

    pub(super) fn attachment_error_toast(
        &mut self,
        message: &'static str,
        retry: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let failure = retry.then(|| Rc::new(()));
        self.attachment_retry = failure.clone();
        if retry && !self.active {
            return;
        }
        let target = self.target;
        let weak = cx.weak_entity();
        let note = crate::toast_stack::Notice::error()
            .id1::<Self>(("attachment", cx.entity_id()))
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
        let note = if let Some(failure) = failure {
            note.action(move |_, _| {
                let weak = weak.clone();
                let failure = failure.clone();
                crate::theme::toast_retry("attachment-error-retry").on_click(
                    move |_, window, cx| {
                        weak.update(cx, |view, cx| {
                            view.retry_attachment(target, &failure, window, cx);
                        })
                        .ok();
                    },
                )
            })
        } else {
            note
        };
        window.push_toast(note, cx);
    }

    pub(super) fn dismiss_attachment_retry_toast(&self, cx: &mut Context<Self>) {
        if self.attachment_retry.is_none() {
            return;
        }
        let window = self.window_handle;
        let seat = cx.weak_entity();
        let key = ("attachment", cx.entity_id());
        cx.defer(move |cx| {
            if seat
                .read_with(cx, |view, _| view.active || view.attachment_retry.is_none())
                .is_ok_and(|keep_toast| keep_toast)
            {
                return;
            }
            // The window or seat may already be closed.
            drop(window.update(cx, |_, window, cx| {
                window.remove_toast1::<Self>(key, cx);
            }));
        });
    }

    pub(super) fn render_attachment_recovery(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        if !self.active || window.has_toast1::<Self>(("attachment", cx.entity_id()), cx) {
            return None;
        }
        let failure = self.attachment_retry.clone()?;
        let target = self.target;
        Some(crate::components::error_state(
            "composer-attachment-content-retry",
            "Couldn’t open the file picker.",
            self.attachment_task.is_some() || self.composer_sending,
            cx.listener(move |view, _, window, cx| {
                view.retry_attachment(target, &failure, window, cx);
            }),
            cx,
        ))
    }

    fn retry_attachment(
        &mut self,
        target: super::SeatViewTarget,
        failure: &Rc<()>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.target == target
            && self
                .attachment_retry
                .as_ref()
                .is_some_and(|current| Rc::ptr_eq(current, failure))
        {
            self.select_attachment(window, cx);
        }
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
        if !self.data.composer_attachments().remove_if_matches(
            self.target.project,
            self.target.seat,
            attachment,
        ) {
            return;
        }
        if self.schedule_selected && self.editor.read(cx).value().is_empty() {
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
