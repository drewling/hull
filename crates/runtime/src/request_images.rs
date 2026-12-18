//! Fits the images of one provider request to that provider's limits. Only the outbound copy
//! changes; stored attachments keep their original bytes.

use crate::{Runtime, RuntimeError, transcript_artifacts::LoadedAttachment};
use futures_util::{StreamExt, TryStreamExt};
use hull_core::{ContentBlock, Message, ToolOutcome};
use hull_providers::{ImageLimits, Provider, Route, RouteId};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, ImageResult, Limits};
use std::{cell::RefCell, io::Cursor, sync::Arc};

/// Images resized at once. A decoded screenshot can take 60 MB.
const PARALLEL_RESIZES: usize = 4;

impl Runtime {
    /// Loads what the messages cite, as this route's provider accepts it. Every request and token
    /// count goes through here. Passing the result back as `loaded` reuses resized copies.
    pub(super) async fn load_request_attachments(
        &self,
        adapter: &dyn Provider,
        route: &Route,
        messages: &mut [Message],
        loaded: &[LoadedAttachment],
    ) -> Result<Vec<LoadedAttachment>, RuntimeError> {
        let attachments = self.load_image_attachments(messages, loaded).await?;
        let attachments = if let Some(limits) = adapter.image_limits(route, image_count(messages)) {
            futures_util::stream::iter(attachments)
                .map(|(artifact, bytes)| {
                    let model = route.model.clone();
                    self.blocking_call(move || {
                        let Some(format) = image_format(artifact.media_type.as_deref()) else {
                            return Ok((artifact, bytes));
                        };
                        let resized = fit(&bytes, format, limits).map_err(|error| {
                            RuntimeError::ImagePreparation {
                                model,
                                reason: error.to_string(),
                            }
                        })?;
                        Ok((artifact, resized.unwrap_or(bytes)))
                    })
                })
                .buffered(PARALLEL_RESIZES)
                .try_collect()
                .await?
        } else {
            attachments
        };
        if let Some(budget) = adapter.attachment_budget(route) {
            omit_historical_attachments(messages, &attachments, loaded, budget);
            attachment_budget(&attachments, messages, budget).map_err(|names| {
                RuntimeError::AttachmentsTooLarge {
                    model: route.model.clone(),
                    names,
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
    pub(crate) async fn project_request_attachments(
        &self,
        route: &Route,
        messages: &mut [Message],
    ) {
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

fn attachment_budget(
    attachments: &[LoadedAttachment],
    messages: &[Message],
    budget: usize,
) -> Result<(), String> {
    let size = attachment_size(messages, attachments);
    if size <= budget {
        return Ok(());
    }
    let names = attachment_names(messages, attachments).join(", ");
    Err(if names.is_empty() {
        "earlier attachments".into()
    } else {
        names
    })
}

fn attachment_size(messages: &[Message], attachments: &[LoadedAttachment]) -> usize {
    attachment_occurrences(messages)
        .iter()
        .map(|(artifact, _)| {
            attachments
                .iter()
                .find(|(candidate, _)| candidate == artifact)
                .map_or(0, |(_, bytes)| bytes.len())
        })
        .sum()
}

/// Removes enough prior attachments from this outbound copy for a new turn to continue. The
/// current submission stays intact so an oversized new attachment gets a clear error instead.
fn omit_historical_attachments(
    messages: &mut [Message],
    attachments: &[LoadedAttachment],
    loaded: &[LoadedAttachment],
    budget: usize,
) {
    let mut excess = attachment_size(messages, attachments).saturating_sub(budget);
    if excess == 0 {
        return;
    }
    let mut omitted = Vec::new();
    for (artifact, _) in attachment_occurrences(messages) {
        let Some((_, bytes)) = attachments
            .iter()
            .find(|(candidate, _)| candidate == &artifact)
        else {
            continue;
        };
        if loaded.iter().any(|(candidate, _)| candidate == &artifact) {
            omitted.push(artifact);
            excess = excess.saturating_sub(bytes.len());
            if excess == 0 {
                break;
            }
        }
    }
    let omitted = RefCell::new(omitted);
    for message in messages {
        message.project_attachments(|block| {
            let artifact = match block {
                ContentBlock::Image { artifact } | ContentBlock::File { artifact, .. } => artifact,
                _ => return None,
            };
            let mut remaining = omitted.borrow_mut();
            let index = remaining.iter().position(|candidate| candidate == artifact)?;
            remaining.remove(index);
            Some("[Earlier attachment omitted because Claude's request attachment limit was reached.]".into())
        });
    }
}

fn attachment_occurrences(messages: &[Message]) -> Vec<(hull_core::ArtifactRef, String)> {
    fn collect(blocks: &[ContentBlock], output: &mut Vec<(hull_core::ArtifactRef, String)>) {
        for block in blocks {
            match block {
                ContentBlock::File { artifact, name } => {
                    output.push((artifact.clone(), name.clone()))
                }
                ContentBlock::Image { artifact } => {
                    output.push((artifact.clone(), artifact.path.to_string()));
                }
                ContentBlock::ToolResult(result) => {
                    if let ToolOutcome::Success { content } = result.outcome() {
                        collect(content, output);
                    }
                }
                _ => {}
            }
        }
    }
    let mut output = Vec::new();
    for message in messages {
        collect(message.content(), &mut output);
    }
    output
}

fn attachment_names(messages: &[Message], attachments: &[LoadedAttachment]) -> Vec<String> {
    let mut output = attachment_occurrences(messages)
        .into_iter()
        .filter(|(artifact, _)| {
            attachments
                .iter()
                .any(|(candidate, _)| candidate == artifact)
        })
        .map(|(_, name)| name)
        .collect::<Vec<_>>();
    output.sort();
    output.dedup();
    output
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
    use hull_core::{ArtifactRef, ContentHash, MessageId, ProjectRelativePath, Role};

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
        let messages = vec![Message::new(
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
            attachment_budget(&attachments, &messages, 7),
            Err("appendix.pdf, report.pdf".into())
        );
    }

    #[test]
    fn historical_overflow_is_omitted_per_reference() {
        let report = attachment("attachments/report");
        let mut messages = vec![Message::new(
            MessageId::new(),
            Role::User,
            vec![
                ContentBlock::File {
                    artifact: report.clone(),
                    name: "report.pdf".into(),
                },
                ContentBlock::File {
                    artifact: report.clone(),
                    name: "report.pdf".into(),
                },
            ],
        )];
        let attachments = vec![(report, vec![0; 4].into())];

        omit_historical_attachments(&mut messages, &attachments, &attachments, 5);

        assert_eq!(attachment_size(&messages, &attachments), 4);
    }
}
