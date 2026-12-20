//! Images in chat: a small copy in the message and the full image in a lightbox. Covers images
//! sent with a message and local files an assistant shows with Markdown `![](path)`.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use gpui::{
    App, AppContext as _, Context, Entity, Image, ImageFormat, ImageSource,
    InteractiveElement as _, IntoElement, ObjectFit, ParentElement, RenderImage, SharedString,
    Styled, StyledImage as _, Window, div, img, px,
};
use gpui_component::{button::Button, button::ButtonVariants as _};
use hull_core::{ArtifactRef, Message, MessageId, Role};

use super::TranscriptView;
use crate::{
    dialogs::WindowDialogExt as _, seat_view::SeatViewTarget, theme::ActiveHullTheme as _,
};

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
    /// A local image file a Markdown image names, under its cache key.
    Shown(SharedString, PathBuf, Option<Arc<()>>),
}

impl ImageOrigin {
    fn key(&self) -> SharedString {
        match self {
            Self::Sent(_, artifact) => artifact.content_hash.to_string().into(),
            Self::Shown(key, _, _) => key.clone(),
        }
    }

    /// Keeps a live reply's identity allocated until its pending thumbnail callback finishes.
    fn live_owner(&self) -> Option<Arc<()>> {
        match self {
            Self::Shown(_, _, owner) => owner.clone(),
            Self::Sent(_, _) => None,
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
        let state = (self.rows_version, self.live_image_keys.clone());
        if self.images_synced.as_ref() == Some(&state) {
            return;
        }
        let rows_changed = self
            .images_synced
            .as_ref()
            .is_none_or(|(version, _)| *version != self.rows_version);
        self.images_synced = Some(state);
        let sent: HashMap<SharedString, ImageOrigin> = self
            .rows
            .iter()
            .filter_map(|row| row.message())
            .flat_map(|message| {
                message_images(message).map(|artifact| {
                    let origin = ImageOrigin::Sent(message.id(), artifact.clone());
                    (origin.key(), origin)
                })
            })
            .collect();
        if rows_changed {
            self.shown_message_images = self
                .rows
                .iter()
                .filter_map(|row| row.message())
                .flat_map(|message| {
                    shown_image_keys(
                        Some(message),
                        &super::presentation::message_text(message),
                        None,
                    )
                })
                .collect();
        }
        let shown: HashSet<SharedString> = self
            .shown_message_images
            .iter()
            .cloned()
            .chain(self.live_image_keys.iter().cloned())
            .collect();
        let stale: Vec<SharedString> = self
            .message_images
            .keys()
            .filter(|key| !sent.contains_key(*key) && !shown.contains(*key))
            .cloned()
            .collect();
        for key in stale {
            if let Some(Thumbnail::Ready(image, _)) =
                Rc::make_mut(&mut self.message_images).remove(&key)
            {
                cx.drop_image(image, None);
            }
        }
        for origin in sent.into_values() {
            self.load_thumbnail(origin, cx);
        }
    }

    pub(super) fn reset_live_image_tracking(&mut self) {
        self.live_image_keys.clear();
        self.live_image_owner = Arc::new(());
    }

    fn tracks_live_image(&self, context: &(SeatViewTarget, Arc<()>)) -> bool {
        self.target == context.0 && Arc::ptr_eq(&self.live_image_owner, &context.1)
    }

    pub(super) fn track_live_image_key(
        &mut self,
        key: SharedString,
        context: &(SeatViewTarget, Arc<()>),
    ) {
        if !self.tracks_live_image(context) {
            return;
        }
        self.live_image_keys.insert(key);
    }

    fn load_thumbnail(&mut self, origin: ImageOrigin, cx: &mut Context<Self>) {
        let key = origin.key();
        if self.message_images.contains_key(&key) {
            return;
        }
        Rc::make_mut(&mut self.message_images).insert(key.clone(), Thumbnail::Loading);
        let live_owner = origin.live_owner();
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
                // `live_owner` must outlive the cache update: a replacement reply can otherwise
                // receive the old owner's address while this completion is still pending.
                drop(live_owner);
            })
            .ok();
        })
        .detach();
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
                ImageOrigin::Shown(_, path, _) => {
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

/// Image cache keys from the Markdown parser the transcript uses to render this row.
fn shown_image_keys(
    message: Option<&Message>,
    text: &str,
    live_context: Option<(SeatViewTarget, Arc<()>)>,
) -> HashSet<SharedString> {
    let Ok(blocks) = gpui_kit::base::text::editor_host::parse_markdown(text, Default::default())
    else {
        return HashSet::new();
    };
    let mut keys = HashSet::new();
    for block in blocks {
        block.visit_images(&mut |image| {
            let (key, _) = shown_image(message, image.url.as_ref(), live_context.clone());
            keys.insert(key);
        });
    }
    keys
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

/// The cache key for the reply still arriving, in place of a message id.
const LIVE: &str = "live";

/// A Markdown image as the message that shows it names it: its cache key and the local image file
/// it leads to. Remote images, other files and paths whose folder is unknown have no file.
fn shown_image(
    message: Option<&Message>,
    url: &str,
    live_context: Option<(SeatViewTarget, Arc<()>)>,
) -> (SharedString, Option<PathBuf>) {
    let owner = message.map_or_else(
        || live_owner(live_context),
        |message| message.id().to_string(),
    );
    let path = match super::links::resolve_link(url, None) {
        Some(super::links::OpenLink::File(path, _))
            if path
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| {
                    SHOWN_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str())
                }) =>
        {
            super::links::message_path(path, message.and_then(Message::path_context))
        }
        _ => None,
    };
    (shown_image_key(&owner, url, path.as_deref()), path)
}

/// The file path is part of the identity: an otherwise identical Markdown URL can resolve under
/// a different saved working directory after a seat changes folders.
fn shown_image_key(owner: &str, url: &str, path: Option<&Path>) -> SharedString {
    let source = path.map_or_else(
        || url.to_owned(),
        |path| path.to_string_lossy().into_owned(),
    );
    format!("{owner}/{source}").into()
}

fn live_owner(context: Option<(SeatViewTarget, Arc<()>)>) -> String {
    let Some((target, owner)) = context else {
        return LIVE.to_owned();
    };
    let project = target
        .project
        .map_or_else(|| "hull".to_owned(), |project| project.to_string());
    format!("{LIVE}/{project}/{}/{:p}", target.seat, Arc::as_ptr(&owner))
}

/// The source for a Markdown image in a message, or in the reply still arriving when there is no
/// message: a local file's thumbnail, loaded on first draw. Other images draw nothing.
pub(super) fn markdown_image(
    weak: gpui::WeakEntity<TranscriptView>,
    message: Option<Message>,
) -> impl Fn(&gpui::SharedUri) -> ImageSource + 'static {
    move |url| {
        let (_, path) = shown_image(message.as_ref(), url.as_ref(), None);
        let url = url.clone();
        let message = message.clone();
        let weak = weak.clone();
        ImageSource::Custom(Arc::new(move |_, cx| {
            let path = path.clone()?;
            let view = weak.upgrade()?;
            let live_context = {
                let transcript = view.read(cx);
                (transcript.target, transcript.live_image_owner.clone())
            };
            let (key, _) = shown_image(message.as_ref(), url.as_ref(), Some(live_context.clone()));
            let live = message.is_none();
            if live {
                let view = view.clone();
                let key = key.clone();
                let live_context = live_context.clone();
                cx.defer(move |cx| {
                    view.update(cx, |this, _| this.track_live_image_key(key, &live_context))
                });
            }
            match view.read(cx).message_images.get(&key) {
                Some(Thumbnail::Ready(image, _)) => Some(Ok(image.clone())),
                Some(_) => None,
                None => {
                    let owner = live.then(|| live_context.1.clone());
                    let origin = ImageOrigin::Shown(key.clone(), path, owner);
                    // Drawing cannot update the view, so the load starts after this frame.
                    cx.defer(move |cx| {
                        view.update(cx, |this, cx| {
                            if live {
                                if !this.tracks_live_image(&live_context) {
                                    return;
                                }
                            }
                            this.load_thumbnail(origin, cx);
                        });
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
    message: Option<Message>,
) -> impl Fn(&gpui::SharedUri, &SharedString, &App) -> Option<gpui::AnyElement> + 'static {
    move |url, alt, cx| {
        let view = weak.upgrade()?;
        let live_context = {
            let transcript = view.read(cx);
            (transcript.target, transcript.live_image_owner.clone())
        };
        let (key, path) = shown_image(message.as_ref(), url.as_ref(), Some(live_context.clone()));
        let path = path?;
        let Some(Thumbnail::Ready(image, size)) = view.read(cx).message_images.get(&key) else {
            return None;
        };
        let id: SharedString = format!("transcript-markdown-image-{url}").into();
        let label: SharedString = if alt.trim().is_empty() {
            "Open image".into()
        } else {
            format!("Open image: {}", alt.trim()).into()
        };
        let origin = ImageOrigin::Shown(key, path, message.is_none().then(|| live_context.1));
        Some(
            thumbnail_button(id, origin, (image, *size), &weak, cx)
                .accessibility_label(label)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{message_images, shown_image_key, shown_image_keys};
    use hull_core::{
        ArtifactRef, ContentBlock, ContentHash, Message, MessageId, ProjectRelativePath, Role,
        SeatId, ToolCallId, ToolOutcome, ToolResult,
    };
    use std::sync::Arc;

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

    #[test]
    fn parsed_markdown_images_do_not_match_url_prefixes() {
        let short = "saved/chart.png";
        let long = "saved/chart.png.backup";
        let keys = shown_image_keys(None, &format!("![chart]({long})"), None);

        assert!(keys.contains(&gpui::SharedString::from(format!("live/{long}"))));
        assert!(!keys.contains(&gpui::SharedString::from(format!("live/{short}"))));
    }

    #[test]
    fn parsed_live_images_follow_markdown_not_lookalikes() {
        let keys = shown_image_keys(
            None,
            "```md\n![not an image](/tmp/ignored.png)\n```\n![a [nested] label](</tmp/chart.png> \"title\")",
            None,
        );

        assert!(keys.contains(&gpui::SharedString::from("live//tmp/chart.png")));
        assert!(!keys.contains(&gpui::SharedString::from("live//tmp/ignored.png")));
    }

    #[test]
    fn live_markdown_image_keys_are_scoped_to_the_seat_and_project() {
        let url = "saved/chart.png";
        let project_a = hull_core::ProjectId::new();
        let project_b = hull_core::ProjectId::new();
        let seat_a = SeatId::new();
        let seat_b = SeatId::new();
        let text = format!("![chart]({url})");
        let target_a = crate::seat_view::SeatViewTarget {
            project: Some(project_a),
            seat: seat_a,
        };
        let different_seat = crate::seat_view::SeatViewTarget {
            project: Some(project_a),
            seat: seat_b,
        };
        let different_project = crate::seat_view::SeatViewTarget {
            project: Some(project_b),
            seat: seat_a,
        };

        let owner = Arc::new(());
        let key_a = shown_image_keys(None, &text, Some((target_a, owner.clone())));
        let key_different_seat =
            shown_image_keys(None, &text, Some((different_seat, owner.clone())));
        let key_different_project =
            shown_image_keys(None, &text, Some((different_project, owner.clone())));
        let replacement_reply = shown_image_keys(None, &text, Some((target_a, Arc::new(()))));

        assert_ne!(key_a, key_different_seat, "a new seat reads its own file");
        assert_ne!(
            key_a, key_different_project,
            "the same seat in another project reads that project's file"
        );
        assert_ne!(
            key_a, replacement_reply,
            "a replacement reply or working directory cannot accept an earlier thumbnail load"
        );
    }

    #[test]
    fn pending_live_image_load_keeps_its_owner_until_completion() {
        let owner = Arc::new(());
        let weak_owner = Arc::downgrade(&owner);
        let origin = super::ImageOrigin::Shown(
            "live/image".into(),
            std::path::PathBuf::from("chart.png"),
            Some(owner.clone()),
        );
        let (started_send, started) = std::sync::mpsc::channel();
        let (finish_send, finish) = std::sync::mpsc::channel();
        let read = std::thread::spawn(move || {
            let owner = origin.live_owner();
            started_send.send(()).unwrap();
            finish.recv().unwrap();
            drop(owner);
        });

        drop(owner);
        started.recv().unwrap();
        assert!(
            weak_owner.upgrade().is_some(),
            "a replacement reply must not reuse an in-flight read's owner address"
        );
        finish_send.send(()).unwrap();
        read.join().unwrap();
        assert!(weak_owner.upgrade().is_none());
    }

    #[test]
    fn shown_image_key_changes_when_the_resolved_working_directory_changes() {
        let url = "chart.png";
        let owner = "live/project/seat";
        let first = shown_image_key(owner, url, Some(std::path::Path::new("/first/chart.png")));
        let second = shown_image_key(owner, url, Some(std::path::Path::new("/second/chart.png")));

        assert_ne!(
            first, second,
            "the same Markdown URL must not reuse a thumbnail from another working directory"
        );
    }
}
