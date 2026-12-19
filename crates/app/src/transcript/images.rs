//! Images in chat: a small copy in the message and the full image in a lightbox. Covers images
//! sent with a message and local files an assistant shows with Markdown `![](path)`.

use std::{collections::HashMap, rc::Rc, sync::Arc};

use gpui::{
    App, AppContext as _, Context, Entity, Image, ImageFormat, ImageSource,
    InteractiveElement as _, IntoElement, ObjectFit, ParentElement, RenderImage, SharedString,
    Styled, StyledImage as _, Window, div, img, px,
};
use gpui_component::{button::Button, button::ButtonVariants as _};
use hull_core::{ArtifactRef, ContentBlock, Message, MessageId, Role};

use super::TranscriptView;
use crate::{dialogs::WindowDialogExt as _, theme::ActiveHullTheme as _};

const THUMBNAIL_WIDTH: f32 = 320.;
const THUMBNAIL_HEIGHT: f32 = 240.;
/// Lightbox room kept around the image, and below it for its caption.
const LIGHTBOX_MARGIN: f32 = 64.;
const CAPTION_HEIGHT: f32 = 28.;
/// Images with more pixels than this are not decoded: 8K by 5K.
const MAX_IMAGE_PIXELS: u64 = 40_000_000;
/// The only local files a Markdown image may name; others stay links.
const SHOWN_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp"];

#[derive(Clone)]
pub(super) enum Thumbnail {
    Loading,
    /// A copy at twice the shown size, and the original's pixel size.
    Ready(Arc<RenderImage>, (u32, u32)),
    Failed,
}

/// Where an image's bytes come from.
#[derive(Clone)]
enum ImageOrigin {
    Sent(MessageId, ArtifactRef),
    /// A local path an assistant wrote, as it appears in the message, under its cache key.
    Shown(
        SharedString,
        String,
        Option<Option<hull_core::MessagePathContext>>,
    ),
}

impl ImageOrigin {
    fn key(&self) -> SharedString {
        match self {
            Self::Sent(_, artifact) => artifact.content_hash.to_string().into(),
            Self::Shown(key, _, _) => key.clone(),
        }
    }
}

/// Thumbnails for the images in the loaded rows, dropped with the rows that show them.
pub(super) type MessageImages = Rc<HashMap<SharedString, Thumbnail>>;

/// The images a message carries, in order.
pub(super) fn message_images(message: &Message) -> impl Iterator<Item = &ArtifactRef> {
    let mut artifacts = Vec::new();
    for block in message.content() {
        block.visit_images(&mut |artifact| artifacts.push(artifact));
    }
    artifacts.into_iter()
}

impl TranscriptView {
    /// Drops thumbnails no loaded row shows and starts those for newly sent images.
    pub(super) fn sync_message_images(&mut self, cx: &mut Context<Self>) {
        let state = (self.rows_version, self.provisional_text.len());
        if self.images_synced == Some(state) {
            return;
        }
        self.images_synced = Some(state);
        let sent: HashMap<SharedString, ImageOrigin> = self
            .rows
            .iter()
            .flat_map(|row| {
                let message = row.message();
                message_images(message).map(|artifact| {
                    let origin = ImageOrigin::Sent(message.id(), artifact.clone());
                    (origin.key(), origin)
                })
            })
            .collect();
        // ponytail: a substring scan per cached Markdown image, only when rows change.
        let texts: Vec<&str> = self
            .rows
            .iter()
            .flat_map(|row| row.message().content())
            .filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .chain([self.provisional_text.as_str()])
            .collect();
        let prefix = format!("{}/", self.target.seat);
        let shown = |key: &SharedString| {
            key.strip_prefix(prefix.as_str()).is_some_and(|url| {
                texts
                    .iter()
                    .any(|text| text.contains(url.split('\0').next().unwrap_or(url)))
            })
        };
        let stale: Vec<SharedString> = self
            .message_images
            .keys()
            .filter(|key| !sent.contains_key(*key) && !shown(key))
            .cloned()
            .collect();
        for key in stale {
            if let Some(Thumbnail::Ready(image, _)) =
                Rc::make_mut(&mut self.message_images).remove(&key)
            {
                cx.drop_image(image, None);
            }
        }
        drop(texts);
        for origin in sent.into_values() {
            self.load_thumbnail(origin, cx);
        }
    }

    fn load_thumbnail(&mut self, origin: ImageOrigin, cx: &mut Context<Self>) {
        let key = origin.key();
        if self.message_images.contains_key(&key) {
            return;
        }
        Rc::make_mut(&mut self.message_images).insert(key.clone(), Thumbnail::Loading);
        let load = self.image_bytes(origin);
        cx.spawn(async move |this, cx| {
            let bytes = load.await;
            let small = cx
                .background_executor()
                .spawn(async move { thumbnail(&bytes.ok()?) })
                .await;
            // The transcript may close, or drop the row, while the image loads.
            this.update(cx, |this, cx| {
                if !this.message_images.contains_key(&key) {
                    return;
                }
                let thumbnail = small.map_or(Thumbnail::Failed, |(image, size)| {
                    Thumbnail::Ready(image, size)
                });
                Rc::make_mut(&mut this.message_images).insert(key, thumbnail);
                this.list.remeasure();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// A Markdown image's cache key: the same path means a different file in another seat.
    fn shown_key(
        &self,
        url: &str,
        context: &Option<Option<hull_core::MessagePathContext>>,
    ) -> SharedString {
        format!("{}/{url}\0{context:?}", self.target.seat).into()
    }

    /// Reads an image's saved bytes, or the local file a Markdown image names.
    fn image_bytes(
        &self,
        origin: ImageOrigin,
    ) -> impl std::future::Future<Output = Result<Arc<[u8]>, String>> + use<> {
        let data = self.data.clone();
        let seat = self
            .target
            .project
            .map(|project| (project, self.target.seat));
        async move {
            match origin {
                ImageOrigin::Sent(message, artifact) => data.message_image(message, artifact).await,
                ImageOrigin::Shown(_, url, context) => {
                    let Some(super::links::OpenLink::File(mut path, _)) =
                        super::links::resolve_link(&url, None)
                    else {
                        return Err("This image is not a local file.".to_owned());
                    };
                    if path.is_relative() && !path.starts_with("~") {
                        if let Some(context) = context {
                            let context = context.ok_or_else(|| {
                                "The original image folder is unavailable.".to_owned()
                            })?;
                            path = context.folders.resolve(&context.working_directory, &path);
                        }
                    }
                    // Larger local files show their alt text and are not read.
                    data.seat_image_file(seat, path, hull_runtime::MAX_IMAGE_BYTES as u64)
                        .await
                }
            }
        }
    }

    /// Opens the full image over the window. It is decoded only while the lightbox is open.
    fn open_image(&mut self, origin: ImageOrigin, window: &mut Window, cx: &mut Context<Self>) {
        let load = self.image_bytes(origin);
        cx.spawn_in(window, async move |_, cx| {
            let bytes = load.await;
            cx.update(|window, cx| {
                let opened = bytes.and_then(|bytes| {
                    let unreadable = || "This image could not be read.".to_owned();
                    let format = image::guess_format(&bytes)
                        .ok()
                        .and_then(|format| ImageFormat::from_mime_type(format.to_mime_type()))
                        .ok_or_else(unreadable)?;
                    let size = image::ImageReader::new(std::io::Cursor::new(&bytes))
                        .with_guessed_format()
                        .ok()
                        .and_then(|reader| reader.into_dimensions().ok())
                        .ok_or_else(unreadable)?;
                    // GPUI decodes every frame of an animation, so only still images open.
                    let animated = format == ImageFormat::Gif
                        || (format == ImageFormat::Webp
                            && image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(&bytes))
                                .is_ok_and(|decoder| decoder.has_animation()));
                    if animated || u64::from(size.0) * u64::from(size.1) > MAX_IMAGE_PIXELS {
                        return Err("This image is too large to open.".to_owned());
                    }
                    Ok((claimed(format, bytes.to_vec(), cx), size))
                });
                match opened {
                    Ok((image, size)) => open_lightbox(image, size, window, cx),
                    Err(reason) => {
                        use crate::toast_stack::{Notice, ToastWindowExt as _};
                        window.push_toast(Notice::error().message(reason).id::<Self>(), cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }
}

/// An image whose decoded pixels are freed with its last viewer.
pub(crate) fn claimed(format: ImageFormat, bytes: Vec<u8>, cx: &mut App) -> Entity<Arc<Image>> {
    cx.new(|cx: &mut Context<Arc<Image>>| {
        let image = Arc::new(Image::from_bytes(format, bytes));
        image.claim_asset(cx);
        cx.on_release(|image, cx| image.clone().release_asset(cx))
            .detach();
        image
    })
}

/// A copy at up to twice the thumbnail size that lays out at the thumbnail size, and the
/// original's pixel size.
fn thumbnail(bytes: &[u8]) -> Option<(Arc<RenderImage>, (u32, u32))> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_IMAGE_PIXELS * 4);
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    reader.limits(limits);
    let image = reader.decode().ok()?;
    let size = (image.width(), image.height());
    let shown = fit(size, (THUMBNAIL_WIDTH, THUMBNAIL_HEIGHT));
    let mut pixels = image
        .thumbnail(THUMBNAIL_WIDTH as u32 * 2, THUMBNAIL_HEIGHT as u32 * 2)
        .into_rgba8();
    let scale = pixels.width() as f32 / shown.0.max(1.);
    // GPUI draws BGRA.
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    let image = RenderImage::new([image::Frame::new(pixels)]).with_scale_factor(scale.max(1.));
    Some((Arc::new(image), size))
}

/// `size` scaled down, never up, to fit `bound`.
fn fit((width, height): (u32, u32), bound: (f32, f32)) -> (f32, f32) {
    let scale = (bound.0 / width.max(1) as f32)
        .min(bound.1 / height.max(1) as f32)
        .min(1.);
    (width as f32 * scale, height as f32 * scale)
}

fn open_lightbox(image: Entity<Arc<Image>>, size: (u32, u32), window: &mut Window, cx: &mut App) {
    window.open_owned_dialog(cx, move |dialog, window, cx| {
        let viewport = window.viewport_size();
        let room = (
            f32::from(viewport.width) - 2. * LIGHTBOX_MARGIN,
            f32::from(viewport.height)
                - crate::shell::TITLEBAR_HEIGHT
                - 2. * LIGHTBOX_MARGIN
                - CAPTION_HEIGHT,
        );
        let (width, height) = fit(size, room);
        dialog
            .close_button(true)
            .overlay_closable(true)
            .w(px(width))
            .bg(gpui::transparent_black())
            .border_0()
            .shadow_none()
            .pt_0()
            .pb_0()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(crate::theme::spacing::SM))
                    .child(
                        img(image.read(cx).clone())
                            .w(px(width))
                            .h(px(height))
                            .object_fit(ObjectFit::Contain)
                            .rounded(px(crate::theme::SURFACE_RADIUS)),
                    )
                    .child(
                        div()
                            .text_size(px(crate::theme::META_SIZE))
                            .text_color(gpui::white())
                            .child(format!("{} × {}", size.0, size.1)),
                    ),
            )
    });
}

/// One thumbnail that opens the lightbox: sized to the image, bordered and rounded.
fn thumbnail_button(
    id: SharedString,
    origin: ImageOrigin,
    (image, size): (&Arc<RenderImage>, (u32, u32)),
    weak: &gpui::WeakEntity<TranscriptView>,
    cx: &App,
) -> Button {
    let (width, height) = fit(size, (THUMBNAIL_WIDTH, THUMBNAIL_HEIGHT));
    let weak = weak.clone();
    Button::new(id.clone())
        .ghost()
        .p_0()
        .w(px(width))
        .h(px(height))
        .rounded(px(crate::theme::SURFACE_RADIUS))
        .border_1()
        .border_color(cx.hull_theme().border)
        .overflow_hidden()
        .tooltip("Open image")
        .accessibility_label("Open image")
        .child(
            img(ImageSource::Render(image.clone()))
                .debug_selector(move || id.to_string())
                .size_full()
                .object_fit(ObjectFit::Cover),
        )
        .on_click(move |_, window, cx| {
            let origin = origin.clone();
            // The transcript may already be closed.
            weak.update(cx, |this, cx| this.open_image(origin, window, cx))
                .ok();
        })
}

/// The images sent with a message, as thumbnails under it.
pub(super) fn render_message_images(
    message: &Message,
    images: &HashMap<SharedString, Thumbnail>,
    weak: &gpui::WeakEntity<TranscriptView>,
    cx: &App,
) -> Option<gpui::Div> {
    let theme = cx.hull_theme();
    let mut row = div().flex().flex_wrap().gap(px(crate::theme::spacing::XS));
    let mut any = false;
    for (index, artifact) in message_images(message).enumerate() {
        any = true;
        let origin = ImageOrigin::Sent(message.id(), artifact.clone());
        let id: SharedString = format!("transcript-image-{index}").into();
        row = row.child(match images.get(&origin.key()) {
            Some(Thumbnail::Ready(image, size)) => {
                thumbnail_button(id, origin, (image, *size), weak, cx).into_any_element()
            }
            Some(Thumbnail::Failed) => div()
                .text_size(px(crate::theme::META_SIZE))
                .text_color(theme.text_muted)
                .child("Image unavailable")
                .into_any_element(),
            Some(Thumbnail::Loading) | None => div()
                .w(px(THUMBNAIL_WIDTH / 2.))
                .h(px(THUMBNAIL_HEIGHT / 2.))
                .rounded(px(crate::theme::SURFACE_RADIUS))
                .bg(theme.surface)
                .into_any_element(),
        });
    }
    if any && message.role() == Role::Tool {
        row = row.child(
            div()
                .text_size(px(crate::theme::META_SIZE))
                .text_color(theme.text_muted)
                .child("Saved image"),
        );
    }
    any.then_some(row)
}

/// The source for a Markdown image in assistant text: a local file's thumbnail, loaded on
/// first draw. Remote and unreadable images draw nothing.
pub(super) fn markdown_image(
    weak: gpui::WeakEntity<TranscriptView>,
    context: Option<Option<hull_core::MessagePathContext>>,
) -> impl Fn(&gpui::SharedUri) -> ImageSource + 'static {
    move |url| {
        let url = url.to_string();
        let local = matches!(
            super::links::resolve_link(&url, None),
            Some(super::links::OpenLink::File(path, _)) if path
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| SHOWN_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str()))
        );
        let weak = weak.clone();
        let context = context.clone();
        ImageSource::Custom(Arc::new(move |_, cx| {
            if !local {
                return None;
            }
            let view = weak.upgrade()?;
            let key = view.read(cx).shown_key(&url, &context);
            match view.read(cx).message_images.get(&key) {
                Some(Thumbnail::Ready(image, _)) => Some(Ok(image.clone())),
                Some(_) => None,
                None => {
                    let origin = ImageOrigin::Shown(key, url.clone(), context.clone());
                    // Drawing cannot update the view, so the load starts after this frame.
                    cx.defer(move |cx| {
                        view.update(cx, |this, cx| this.load_thumbnail(origin, cx));
                    });
                    None
                }
            }
        }))
    }
}

/// A Markdown image's local file as the same thumbnail a sent image has, once it has loaded.
/// Until then, and for remote images, the Markdown view draws it from `markdown_image`.
pub(super) fn markdown_thumbnail(
    weak: gpui::WeakEntity<TranscriptView>,
    context: Option<Option<hull_core::MessagePathContext>>,
) -> impl Fn(&gpui::SharedUri, &SharedString, &App) -> Option<gpui::AnyElement> + 'static {
    move |url, alt, cx| {
        let view = weak.upgrade()?;
        let url = url.to_string();
        let key = view.read(cx).shown_key(&url, &context);
        let Some(Thumbnail::Ready(image, size)) = view.read(cx).message_images.get(&key) else {
            return None;
        };
        let id: SharedString = format!("transcript-markdown-image-{url}").into();
        let label: SharedString = if alt.trim().is_empty() {
            "Open image".into()
        } else {
            format!("Open image: {}", alt.trim()).into()
        };
        let origin = ImageOrigin::Shown(key, url, context.clone());
        Some(
            thumbnail_button(id, origin, (image, *size), &weak, cx)
                .accessibility_label(label)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::message_images;
    use hull_core::{
        ArtifactRef, ContentBlock, ContentHash, Message, MessageId, ProjectRelativePath, Role,
        ToolCallId, ToolOutcome, ToolResult,
    };

    #[test]
    fn tool_result_images_reach_the_transcript_thumbnail_and_click_path() {
        let artifact = ArtifactRef {
            path: ProjectRelativePath::new("saved/image.png").unwrap(),
            content_hash: ContentHash::sha256(b"saved image"),
            media_type: Some("image/png".into()),
        };
        let call_id = ToolCallId::new();
        let message = Message::new(
            MessageId::new(),
            Role::Tool,
            vec![ContentBlock::ToolResult(ToolResult::new(
                call_id,
                ToolOutcome::Success {
                    content: vec![ContentBlock::ToolResult(ToolResult::new(
                        ToolCallId::new(),
                        ToolOutcome::Success {
                            content: vec![ContentBlock::Image {
                                artifact: artifact.clone(),
                            }],
                        },
                    ))],
                },
            ))],
        );

        let run = hull_core::RunId::new();
        let mut pairs = super::super::TranscriptToolPairs::default();
        pairs.results.insert(
            (run, call_id),
            super::super::Pairing::Result { row: 1, block: 0 },
        );
        let visible =
            super::super::transcript_message_without_paired_results(&message, run, &pairs).unwrap();
        assert_eq!(visible.id(), message.id());
        assert_eq!(message_images(&visible).collect::<Vec<_>>(), [&artifact]);
    }
}
