//! Shows the model a local PNG or JPEG, stored as an attachment like any other tool image.
use super::open;
use crate::{Runtime, RuntimeError, request_images, transcript_artifacts::MAX_ATTACHMENT_BYTES};
use hull_core::{ContentBlock, RunContext, ToolOutcome};
use hull_providers::RouteId;
use image::ImageFormat;
use std::{io::Read, path::Path};

struct LocalImage {
    format: ImageFormat,
    bytes: Vec<u8>,
    width: u32,
    height: u32,
}

impl Runtime {
    /// `None` when the file is not a PNG or JPEG or cannot be opened, so the text read reports it.
    pub(super) async fn read_image(
        &self,
        context: &RunContext,
        path: &str,
        resolved: &Path,
    ) -> Result<Option<ToolOutcome>, RuntimeError> {
        let resolved = resolved.to_owned();
        let Some(image) = self.blocking_call(move || Ok(load(&resolved))).await? else {
            return Ok(None);
        };
        let run = self.run_record(context.project(), context.run).await?;
        if let Some(run) = run
            && let route = RouteId::from(run.route_id.as_str())
            && let Some(listed) = self.listed_model(&route, &run.model).await
            && listed.accepts_images == Some(false)
        {
            return Ok(Some(crate::tools::tool_error(
                "images_unsupported",
                format!(
                    "{path:?} is an image, and {} takes only text. Ask a seat whose model sees images to read this path, or tell the user to choose one.",
                    run.model
                ),
            )));
        }
        let image = match image {
            Ok(image) => image,
            Err(reason) => {
                return Ok(Some(crate::tools::tool_error(
                    "image_read_failed",
                    format!("{path:?} could not be shown: {reason}"),
                )));
            }
        };
        let text = format!(
            "{path}: {} x {} pixel image, attached.",
            image.width, image.height
        );
        let artifact = self
            .write_image_attachment(image.bytes, image.format.to_mime_type().to_owned())
            .await?;
        Ok(Some(ToolOutcome::Success {
            content: vec![
                ContentBlock::Text { text },
                ContentBlock::Image { artifact },
            ],
        }))
    }
}

/// Decodes the image before it is stored: a provider rejects every later request that carries a
/// broken one.
fn load(path: &Path) -> Option<Result<LocalImage, String>> {
    let mut file = open::open_path(path).ok()?;
    let mut bytes = Vec::new();
    (&mut file).take(8).read_to_end(&mut bytes).ok()?;
    let format = image::guess_format(&bytes)
        .ok()
        .filter(|format| matches!(format, ImageFormat::Png | ImageFormat::Jpeg))?;
    let rest = (MAX_ATTACHMENT_BYTES + 1 - bytes.len()) as u64;
    if let Err(error) = file.take(rest).read_to_end(&mut bytes) {
        return Some(Err(error.to_string()));
    }
    if bytes.len() > MAX_ATTACHMENT_BYTES {
        return Some(Err(
            "it is larger than 32 MiB. Save a smaller copy and read that.".to_owned(),
        ));
    }
    Some(
        request_images::decoded_size(&bytes, format)
            .map(|(width, height)| LocalImage {
                format,
                bytes,
                width,
                height,
            })
            .map_err(|error| error.to_string()),
    )
}
