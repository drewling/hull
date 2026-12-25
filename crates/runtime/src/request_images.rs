//! Prepares the images of one provider request: older ones give way to a line saying how to open
//! them, and the rest are made smaller and fitted to the provider's limits. Only the outbound
//! copy changes; stored attachments keep their original bytes.

use crate::{
    Runtime, RuntimeError,
    transcript_artifacts::{LoadedAttachment, cited_attachments, read_attachment},
};
use futures_util::{StreamExt, TryStreamExt};
use hull_core::{ArtifactRef, ContentBlock, ContentHash, Message, MessageId, Role, ToolOutcome};
use hull_providers::{ImageLimits, Provider, Route, RouteId};
use image::{
    DynamicImage, ImageDecoder, ImageError, ImageFormat, ImageReader, ImageResult, Limits,
    error::EncodingError,
};
use std::{
    collections::{HashMap, VecDeque},
    io::Cursor,
    path::PathBuf,
    sync::{Arc, PoisonError},
};

/// Images resized at once. A decoded screenshot can take 60 MB.
const PARALLEL_RESIZES: usize = 4;
/// Older images leave a request this many at a time, so its start stays the same between steps
/// and the provider's prompt cache keeps working. At least this many are always sent.
const IMAGE_STEP: usize = 10;
/// How the line that replaces an older image starts.
pub(crate) const LEFT_OUT: &str = "[Earlier image (";
/// Keeps interface text readable.
const WEBP_QUALITY: f32 = 85.0;
/// Most resized bytes kept for later turns, about three full Claude requests.
const RESIZED_CACHE_BYTES: usize = 64 * 1024 * 1024;

/// The file and the limits a copy was resized for.
type ResizedKey = (ContentHash, usize);

/// An attachment as a turn's last request sent it, and the image size it was fitted to.
pub(crate) type SentAttachment = (LoadedAttachment, Option<usize>);

/// Resized copies kept across turns, least recently sent first, so a chat's images are not
/// decoded and encoded again every turn.
#[derive(Default)]
pub(crate) struct ResizedImages {
    copies: VecDeque<(ResizedKey, Arc<[u8]>)>,
    bytes: usize,
}

impl ResizedImages {
    fn get(&mut self, key: &ResizedKey) -> Option<Arc<[u8]>> {
        let index = self.copies.iter().position(|(kept, _)| kept == key)?;
        let entry = self.copies.remove(index)?;
        let copy = entry.1.clone();
        self.copies.push_back(entry);
        Some(copy)
    }

    fn insert(&mut self, key: ResizedKey, copy: Arc<[u8]>) {
        // Two requests can resize the same image at once.
        if self.get(&key).is_some() {
            return;
        }
        self.bytes += copy.len();
        self.copies.push_back((key, copy));
        while self.bytes > RESIZED_CACHE_BYTES {
            let Some((_, oldest)) = self.copies.pop_front() else {
                break;
            };
            self.bytes -= oldest.len();
        }
    }
}

/// Which attachments a request keeps when together they exceed the provider's budget.
pub(crate) enum KeepAttachments<'a> {
    /// The turn being answered must fit whole; older history gives way, newest kept first.
    Turn(&'a (dyn Fn(MessageId) -> bool + Sync)),
    /// A summary request: any attachment that does not fit gives way.
    None,
}

impl<'a> KeepAttachments<'a> {
    /// Whether a message belongs to the turn being answered.
    fn current(&self) -> &'a (dyn Fn(MessageId) -> bool + Sync) {
        match *self {
            Self::Turn(current) => current,
            Self::None => &|_| false,
        }
    }
}

impl Runtime {
    /// Projects and loads what the messages cite, as this route's provider accepts it. Every
    /// request goes through here. `sent` holds what the turn's last request carried, so later
    /// steps read only what is new. An image's original is dropped once it has a smaller copy,
    /// and smaller copies are reused across turns.
    pub(super) async fn load_request_attachments(
        &self,
        adapter: &dyn Provider,
        route: &Route,
        messages: &mut [Message],
        sent: &mut Vec<SentAttachment>,
        keep: KeepAttachments<'_>,
    ) -> Result<Vec<LoadedAttachment>, RuntimeError> {
        self.project_request_attachments(route, messages).await;
        leave_out_old_images(messages, keep.current(), |artifact| {
            self.attachment_path(artifact)
        });
        let limits = adapter.image_limits(route, image_count(messages));
        let prepared: Vec<SentAttachment> = futures_util::stream::iter(cited_attachments(messages))
            .map(|artifact| {
                let limits = limits.filter(|_| artifact.is_image());
                let fitted_to = limits.map(|limits| limits.max_bytes);
                let earlier = sent
                    .iter()
                    .find(|((kept, _), to)| *kept == artifact && *to == fitted_to)
                    .cloned();
                let root = self.inner.artifact_root.clone();
                let resized_images = self.inner.resized_images.clone();
                let model = route.model.clone();
                async move {
                    if let Some(earlier) = earlier {
                        return Ok(earlier);
                    }
                    self.blocking_call(move || {
                        let read = || {
                            read_attachment(&root, &artifact)
                                .ok_or(RuntimeError::AttachmentUnavailable)
                        };
                        let Some(limits) = limits else {
                            let bytes = read()?;
                            return Ok(((artifact, bytes), None));
                        };
                        let key = (artifact.content_hash.clone(), limits.max_bytes);
                        let cache = || {
                            resized_images
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner)
                        };
                        // A kept copy was made from bytes that matched this hash.
                        if let Some(copy) = cache().get(&key) {
                            return Ok(((artifact, copy), fitted_to));
                        }
                        let bytes = read()?;
                        let copy = fit(&bytes, limits).map_err(|error| {
                            RuntimeError::ImagePreparation {
                                model,
                                reason: error.to_string(),
                            }
                        })?;
                        let copy = copy.unwrap_or(bytes);
                        cache().insert(key, copy.clone());
                        Ok(((artifact, copy), fitted_to))
                    })
                    .await
                }
            })
            .buffered(PARALLEL_RESIZES)
            .try_collect()
            .await?;
        *sent = prepared;
        let attachments: Vec<_> = sent
            .iter()
            .map(|(attachment, _)| attachment.clone())
            .collect();
        if let Some(budget) = limits.and_then(|limits| limits.attachment_budget) {
            fit_attachments(messages, &attachments, budget, keep.current()).map_err(|names| {
                RuntimeError::AttachmentsTooLarge {
                    model: route.model.clone(),
                    names: names.join(", "),
                }
            })?;
        }
        Ok(attachments)
    }

    pub(crate) async fn accepts_images(&self, route: &RouteId, model: &str) -> bool {
        self.listed_model(route, model)
            .await
            .is_none_or(|listed| listed.accepts_images != Some(false))
    }

    /// Projects saved messages for this route without altering the persisted transcript.
    async fn project_request_attachments(&self, route: &Route, messages: &mut [Message]) {
        let images = self.accepts_images(&route.id, &route.model).await;
        for message in messages {
            message.project_attachments(|block| match block {
                ContentBlock::Image { .. } if !images => Some("[Earlier image omitted on this text-only model.]".into()),
                ContentBlock::File { artifact, name } if artifact.is_local_file() => {
                    let path = self.attachment_path(artifact);
                    Some(format!("Local attachment {name:?} at {path:?}. Read only relevant ranges with project.read_file or extract selected PDF pages with PDFKit via shell."))
                }
                _ => None,
            });
        }
    }
}

/// Replaces the oldest images outside the turn being answered, `IMAGE_STEP` at a time, with a line
/// that says how to open each again.
fn leave_out_old_images(
    messages: &mut [Message],
    current: &dyn Fn(MessageId) -> bool,
    path: impl Fn(&ArtifactRef) -> PathBuf,
) {
    let mut left_out = past_the_step(image_count(messages));
    if left_out == 0 {
        return;
    }
    let mut calls = HashMap::new();
    let mut tools = HashMap::new();
    for block in messages.iter().flat_map(Message::content) {
        match block {
            ContentBlock::ToolCall(call) => {
                calls.insert(call.id(), call.name().to_owned());
            }
            ContentBlock::ToolResult(result) => {
                if let ToolOutcome::Success { content } = result.outcome()
                    && let Some(tool) = calls.get(&result.call_id())
                {
                    for block in content {
                        if let ContentBlock::Image { artifact } = block {
                            tools.insert(artifact.path.as_str().to_owned(), tool.clone());
                        }
                    }
                }
            }
            _ => {}
        }
    }
    for message in messages.iter_mut().filter(|message| !current(message.id())) {
        message.project_attachments(|block| {
            let ContentBlock::Image { artifact } = block else {
                return None;
            };
            left_out = left_out.checked_sub(1)?;
            let source = tools
                .get(artifact.path.as_str())
                .map_or("attached to a message", String::as_str);
            let path = path(artifact);
            Some(format!(
                "{LEFT_OUT}{source}) left out. Do not guess what it showed: to see it, open {path:?} with project.read_file.]"
            ))
        });
    }
}

/// How many of this many images are old enough to leave a request.
const fn past_the_step(images: usize) -> usize {
    (images / IMAGE_STEP).saturating_sub(1) * IMAGE_STEP
}

/// Images this request leaves out that the one answered by `messages[reply]` still sent. A turn is
/// taken to start at its last user message.
pub(crate) fn left_out_since(messages: &[Message], reply: usize) -> usize {
    let left_out = |messages: &[Message]| {
        count_blocks(
            messages,
            &|block| matches!(block, ContentBlock::Text { text } if text.starts_with(LEFT_OUT)),
        )
    };
    let all = |messages| image_count(messages) + left_out(messages);
    let asked = &messages[..reply];
    let turn = asked
        .iter()
        .rposition(|message| message.role() == Role::User)
        .unwrap_or(0);
    let then = past_the_step(all(asked)).min(all(&asked[..turn]));
    left_out(messages).saturating_sub(then)
}

/// Reserve the current turn first, then keep the most recent history that fits. Identical files
/// can occur in both, and each reference costs another copy on the wire. Fails with the names of
/// the current-turn attachments that do not fit.
fn fit_attachments(
    messages: &mut [Message],
    attachments: &[LoadedAttachment],
    mut remaining: usize,
    current: &dyn Fn(MessageId) -> bool,
) -> Result<(), Vec<String>> {
    if attachments.is_empty() {
        return Ok(());
    }
    let mut overflow = Vec::new();
    for required in [true, false] {
        for message in messages
            .iter_mut()
            .rev()
            .filter(|m| current(m.id()) == required)
        {
            message.project_attachments(|block| {
                let (artifact, name) = match block {
                    ContentBlock::File { artifact, name } => (artifact, name.as_str()),
                    // The composer's name for an image, which keeps no file name.
                    ContentBlock::Image { artifact } => (artifact, "image"),
                    _ => return None,
                };
                let (_, bytes) = attachments
                    .iter()
                    .find(|(candidate, _)| candidate == artifact)?;
                if let Some(left) = remaining.checked_sub(bytes.len()) {
                    remaining = left;
                    None
                } else if required {
                    overflow.push(name.to_owned());
                    None
                } else {
                    Some("[Earlier attachment omitted to fit the model’s request limit.]".into())
                }
            });
        }
        if !overflow.is_empty() {
            overflow.sort();
            overflow.dedup();
            return Err(overflow);
        }
    }
    Ok(())
}

/// Image blocks the request sends, counting an image cited twice twice.
pub(crate) fn image_count(messages: &[Message]) -> usize {
    count_blocks(messages, &|block| {
        matches!(block, ContentBlock::Image { .. })
    })
}

/// Blocks that match, including those inside tool results.
fn count_blocks(messages: &[Message], matches: &dyn Fn(&ContentBlock) -> bool) -> usize {
    fn count(blocks: &[ContentBlock], matches: &dyn Fn(&ContentBlock) -> bool) -> usize {
        blocks
            .iter()
            .map(|block| match block {
                ContentBlock::ToolResult(result) => match result.outcome() {
                    ToolOutcome::Success { content } => count(content, matches),
                    _ => 0,
                },
                block => usize::from(matches(block)),
            })
            .sum()
    }
    messages
        .iter()
        .map(|message| count(message.content(), matches))
        .sum()
}

/// Reads the format from the bytes, which may be a copy made earlier.
fn image_reader(bytes: &[u8]) -> ImageResult<ImageReader<Cursor<&[u8]>>> {
    Ok(ImageReader::new(Cursor::new(bytes)).with_guessed_format()?)
}

/// The width and height the image's header gives.
pub(crate) fn dimensions(bytes: &[u8]) -> ImageResult<(u32, u32)> {
    image_reader(bytes)?.into_dimensions()
}

/// Decodes the whole image to prove a provider can, and returns its width and height.
pub(crate) fn decoded_size(bytes: &[u8], format: ImageFormat) -> ImageResult<(u32, u32)> {
    let image = decode(ImageReader::with_format(Cursor::new(bytes), format).into_decoder()?)?;
    Ok((image.width(), image.height()))
}

/// A smaller WebP copy, within the limits, or `None` when the image already fits and WebP would
/// not shrink it.
fn fit(bytes: &[u8], limits: ImageLimits) -> ImageResult<Option<Arc<[u8]>>> {
    let decoder = image_reader(bytes)?.into_decoder()?;
    let (width, height) = decoder.dimensions();
    let fits = width.max(height) <= ImageLimits::MAX_SIDE && bytes.len() <= limits.max_bytes;
    if fits && bytes.starts_with(b"RIFF") {
        return Ok(None);
    }
    if fits {
        // It can be sent as it is, so a file Hull fails to re-encode must not stop the chat.
        let copy = decode(decoder).and_then(|image| webp(&image));
        return Ok(copy
            .inspect_err(|error| tracing::warn!(%error, "sending an image as it is stored"))
            .ok()
            .filter(|copy| copy.len() < bytes.len())
            .map(Into::into));
    }
    let image = decode(decoder)?;
    let mut side = width.max(height).min(ImageLimits::MAX_SIDE);
    loop {
        let resized = webp(&image.resize(side, side, image::imageops::FilterType::Triangle))?;
        if resized.len() <= limits.max_bytes {
            return Ok(Some(resized.into()));
        }
        side = side * 3 / 4;
    }
}

fn webp(image: &DynamicImage) -> ImageResult<Vec<u8>> {
    let failed = |reason: String| {
        let format = ImageFormat::WebP.into();
        ImageError::Encoding(EncodingError::new(format, reason))
    };
    let mut config =
        webp::WebPConfig::new().map_err(|()| failed("WebP is unavailable".to_owned()))?;
    config.quality = WEBP_QUALITY;
    // Nearly as small as the default effort, in about half the time.
    config.method = 2;
    let (width, height) = (image.width(), image.height());
    let encoded = if image.color().has_alpha() {
        webp::Encoder::from_rgba(&image.to_rgba8(), width, height).encode_advanced(&config)
    } else {
        webp::Encoder::from_rgb(&image.to_rgb8(), width, height).encode_advanced(&config)
    };
    encoded
        .map(|bytes| bytes.to_vec())
        .map_err(|error| failed(format!("{error:?}")))
}

/// Decodes the pixels the way up a viewer shows them, refusing images too large for memory.
fn decode(mut decoder: impl ImageDecoder) -> ImageResult<DynamicImage> {
    Limits::default().reserve(decoder.total_bytes())?;
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{ContentHash, ProjectRelativePath, ToolCall, ToolCallId, ToolResult};

    fn attachment(path: &str) -> ArtifactRef {
        ArtifactRef {
            path: ProjectRelativePath::new(path).unwrap(),
            content_hash: ContentHash::sha256(path.as_bytes()),
            media_type: Some("application/pdf".into()),
        }
    }

    #[test]
    fn attachment_budget_names_the_files_that_exceed_it() {
        let report = attachment("attachments/report");
        let appendix = attachment("attachments/appendix");
        let mut messages = vec![Message::new(
            MessageId::new(),
            Role::User,
            vec![
                ContentBlock::File {
                    artifact: report.clone(),
                    name: "report.pdf".into(),
                },
                ContentBlock::File {
                    artifact: appendix.clone(),
                    name: "appendix.pdf".into(),
                },
            ],
        )];
        let attachments = vec![(report, vec![0; 4].into()), (appendix, vec![0; 4].into())];

        assert_eq!(
            fit_attachments(&mut messages, &attachments, 7, &|_| true),
            Err(vec!["appendix.pdf".to_owned()])
        );
    }

    #[test]
    fn an_image_within_limits_that_will_not_decode_is_sent_as_it_is() {
        let mut bytes = Vec::new();
        DynamicImage::new_rgb8(64, 64)
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .unwrap();
        // The header still reads; the pixels stop short.
        bytes.truncate(bytes.len() / 2);
        assert!(decoded_size(&bytes, ImageFormat::Png).is_err());
        assert!(fit(&bytes, ImageLimits::OPENAI).unwrap().is_none());
    }

    #[test]
    fn historical_overflow_is_omitted_per_reference() {
        let report = attachment("attachments/report");
        let file = ContentBlock::File {
            artifact: report.clone(),
            name: "report.pdf".into(),
        };
        let current = MessageId::new();
        let mut messages = [
            Message::new(MessageId::new(), Role::User, vec![file.clone()]),
            Message::new(current, Role::User, vec![file.clone()]),
        ];
        let attachments = [(report, vec![0; 4].into())];
        fit_attachments(&mut messages, &attachments, 4, &|id| id == current).unwrap();
        assert!(matches!(messages[0].content(), [ContentBlock::Text { .. }]));
        assert_eq!(messages[1].content(), &[file]);
    }

    #[test]
    fn older_images_leave_in_steps_so_the_start_of_the_chat_stays_the_same() {
        let screenshot = |index: usize| {
            let call = ToolCall::new(ToolCallId::new(), "cua.screenshot", serde_json::json!({}));
            let call = call.unwrap();
            let id = call.id();
            let artifact = attachment(&format!("attachments/{index}"));
            [
                Message::new(
                    MessageId::new(),
                    Role::Assistant,
                    vec![ContentBlock::ToolCall(call)],
                ),
                Message::new(
                    MessageId::new(),
                    Role::Tool,
                    vec![ContentBlock::ToolResult(ToolResult::new(
                        id,
                        ToolOutcome::Success {
                            content: vec![ContentBlock::Image { artifact }],
                        },
                    ))],
                ),
            ]
        };
        let history: Vec<Message> = (0..45).flat_map(screenshot).collect();
        let path = |artifact: &ArtifactRef| PathBuf::from("/data").join(artifact.path.as_str());
        let sent = |screenshots: usize, answering: usize| {
            let mut messages = history[..screenshots * 2].to_vec();
            let turn: Vec<_> = messages[(screenshots - answering) * 2..]
                .iter()
                .map(Message::id)
                .collect();
            leave_out_old_images(&mut messages, &|id| turn.contains(&id), path);
            messages
        };

        let mut moves = 0;
        for screenshots in 20..40 {
            let (before, after) = (sent(screenshots, 1), sent(screenshots + 1, 1));
            moves += usize::from(after[..before.len()] != before[..]);
            assert!((10..20).contains(&image_count(&after)), "{screenshots}");
        }
        assert_eq!(
            moves, 2,
            "the start changes only once every ten screenshots"
        );

        // The turn being answered keeps all of its images.
        assert_eq!(image_count(&sent(45, 30)), 30);

        let messages = sent(20, 1);
        let ContentBlock::ToolResult(result) = &messages[1].content()[0] else {
            panic!("the result stays")
        };
        let ToolOutcome::Success { content } = result.outcome() else {
            panic!("the result still succeeded")
        };
        assert_eq!(
            content,
            &[ContentBlock::Text {
                text: "[Earlier image (cua.screenshot) left out. Do not guess what it showed: to see it, open \"/data/attachments/0\" with project.read_file.]".into()
            }]
        );
    }
}
