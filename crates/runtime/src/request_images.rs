//! Fits the images of one provider request to that provider's limits. Only the outbound copy
//! changes; stored attachments keep their original bytes.

use crate::{Runtime, RuntimeError, transcript_artifacts::LoadedAttachment};
use futures_util::{StreamExt, TryStreamExt};
use hull_core::{ContentBlock, ContentHash, Message, MessageId, ToolOutcome};
use hull_providers::{ImageLimits, Provider, Route, RouteId};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, ImageResult, Limits};
use std::{
    collections::VecDeque,
    io::Cursor,
    sync::{Arc, PoisonError},
};

/// Images resized at once. A decoded screenshot can take 60 MB.
const PARALLEL_RESIZES: usize = 4;
/// Most resized bytes kept for later turns, about three full Claude requests.
const RESIZED_CACHE_BYTES: usize = 64 * 1024 * 1024;

/// The file and the limits a copy was resized for.
type ResizedKey = (ContentHash, u32, usize);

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

impl Runtime {
    /// Projects and loads what the messages cite, as this route's provider accepts it. Every
    /// request and token count goes through here. Resized copies are reused across turns.
    pub(super) async fn load_request_attachments(
        &self,
        adapter: &dyn Provider,
        route: &Route,
        messages: &mut [Message],
        loaded: &[LoadedAttachment],
        keep: KeepAttachments<'_>,
    ) -> Result<Vec<LoadedAttachment>, RuntimeError> {
        self.project_request_attachments(route, messages).await;
        let attachments = self.load_image_attachments(messages, loaded).await?;
        let Some(limits) = adapter.image_limits(route, image_count(messages)) else {
            return Ok(attachments);
        };
        let attachments: Vec<_> = futures_util::stream::iter(attachments)
            .map(|(artifact, bytes)| {
                let model = route.model.clone();
                let resized_images = self.inner.resized_images.clone();
                self.blocking_call(move || {
                    let Some(format) = image_format(artifact.media_type.as_deref()) else {
                        return Ok((artifact, bytes));
                    };
                    let key = (
                        artifact.content_hash.clone(),
                        limits.max_side,
                        limits.max_bytes,
                    );
                    let cache = || {
                        resized_images
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                    };
                    if let Some(copy) = cache().get(&key) {
                        return Ok((artifact, copy));
                    }
                    let resized = fit(&bytes, format, limits).map_err(|error| {
                        RuntimeError::ImagePreparation {
                            model,
                            reason: error.to_string(),
                        }
                    })?;
                    if let Some(copy) = &resized {
                        cache().insert(key, copy.clone());
                    }
                    Ok((artifact, resized.unwrap_or(bytes)))
                })
            })
            .buffered(PARALLEL_RESIZES)
            .try_collect()
            .await?;
        let current: &dyn Fn(MessageId) -> bool = match keep {
            KeepAttachments::Turn(current) => current,
            KeepAttachments::None => &|_| false,
        };
        if let Some(budget) = limits.attachment_budget {
            fit_attachments(messages, &attachments, budget, current).map_err(|names| {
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
    fn count(blocks: &[ContentBlock]) -> usize {
        blocks
            .iter()
            .map(|block| match block {
                ContentBlock::Image { .. } => 1,
                ContentBlock::ToolResult(result) => match result.outcome() {
                    ToolOutcome::Success { content } => count(content),
                    _ => 0,
                },
                _ => 0,
            })
            .sum()
    }
    messages
        .iter()
        .map(|message| count(message.content()))
        .sum()
}

fn image_format(media_type: Option<&str>) -> Option<ImageFormat> {
    match media_type? {
        "image/png" => Some(ImageFormat::Png),
        "image/jpeg" => Some(ImageFormat::Jpeg),
        _ => None,
    }
}

/// Decodes the whole image to prove a provider can, and returns its width and height.
pub(crate) fn decoded_size(bytes: &[u8], format: ImageFormat) -> ImageResult<(u32, u32)> {
    let image = decode(ImageReader::with_format(Cursor::new(bytes), format).into_decoder()?)?;
    Ok((image.width(), image.height()))
}

/// A copy within the limits, or `None` when the image already fits, which reads only its header.
fn fit(bytes: &[u8], format: ImageFormat, limits: ImageLimits) -> ImageResult<Option<Arc<[u8]>>> {
    let decoder = ImageReader::with_format(Cursor::new(bytes), format).into_decoder()?;
    let (width, height) = decoder.dimensions();
    if width.max(height) <= limits.max_side && bytes.len() <= limits.max_bytes {
        return Ok(None);
    }
    let image = decode(decoder)?;
    let mut side = width.max(height).min(limits.max_side);
    loop {
        let mut resized = Vec::new();
        image
            .resize(side, side, image::imageops::FilterType::Triangle)
            .write_to(&mut Cursor::new(&mut resized), format)?;
        if resized.len() <= limits.max_bytes {
            return Ok(Some(resized.into()));
        }
        // A resized PNG can take more bytes than its source.
        side = side * 3 / 4;
    }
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
    use hull_core::{ArtifactRef, ContentHash, ProjectRelativePath, Role};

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
}
