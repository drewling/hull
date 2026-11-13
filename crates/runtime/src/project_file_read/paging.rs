//! Bounded observed-version reads. These do not promise an atomic filesystem snapshot.
use super::open::open_bound;
use crate::project_root::BoundProjectRoot;
use hull_core::{ContentBlock, ContentHash, ProjectRelativePath, ToolOutcome};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::io::Read;
use tokio_util::sync::CancellationToken;

pub(super) const MAX_PAGE_BYTES: usize = 64 * 1024;
const MAX_RESPONSE_BYTES: usize = 512 * 1024;

pub(super) struct Request {
    offset: u64,
    max_bytes: usize,
    version: Option<ContentHash>,
}

impl Request {
    pub(super) fn first_page() -> Self {
        Self {
            offset: 0,
            max_bytes: MAX_PAGE_BYTES,
            version: None,
        }
    }

    pub(super) fn parse(arguments: &serde_json::Value) -> Result<Self, PageError> {
        let offset = arguments
            .get("offset")
            .map_or(Ok(0), |value| value.as_u64().ok_or(PageError::InvalidPage))?;
        let max_bytes = arguments
            .get("max_bytes")
            .map_or(Ok(MAX_PAGE_BYTES), |value| {
                value
                    .as_u64()
                    .and_then(|value| usize::try_from(value).ok())
                    .ok_or(PageError::InvalidPage)
            })?;
        let version = arguments
            .get("version")
            .map(|value| {
                value
                    .as_str()
                    .and_then(|value| ContentHash::new(value).ok())
                    .ok_or(PageError::InvalidPage)
            })
            .transpose()?;
        if !(4..=MAX_PAGE_BYTES).contains(&max_bytes)
            || offset.checked_add(max_bytes as u64).is_none()
            || (offset > 0 && version.is_none())
        {
            return Err(PageError::InvalidPage);
        }
        Ok(Self {
            offset,
            max_bytes,
            version,
        })
    }
}

#[derive(Debug)]
pub(super) enum PageError {
    InvalidPage,
    InvalidUtf8,
    Changed,
    Cancelled,
    Read,
}

impl PageError {
    pub(super) fn outcome(&self) -> ToolOutcome {
        let (code, message) = match self {
            Self::InvalidPage => (
                "invalid_file_page",
                "Use a UTF-8 byte boundary offset, max_bytes from 4 to 65536, and the returned version for continuation.",
            ),
            Self::InvalidUtf8 => ("file_not_utf8", "The file is not valid UTF-8 text."),
            Self::Changed => (
                "file_version_changed",
                "Observed file content changed. Restart the read at offset 0 without a version.",
            ),
            Self::Cancelled => (
                "file_read_cancelled",
                "File read was cancelled; no page or edit authority was returned.",
            ),
            Self::Read => (
                "file_read_failed",
                "A regular project file could not be read safely.",
            ),
        };
        ToolOutcome::Error {
            code: code.into(),
            message: message.into(),
        }
    }
}

#[derive(Serialize)]
struct Page {
    text: String,
    version: String,
    offset: u64,
    end_offset: u64,
    total_bytes: u64,
    next_offset: Option<u64>,
    has_more: bool,
    complete: bool,
    consistency: &'static str,
}

pub(super) struct PageRead {
    pub(super) outcome: ToolOutcome,
    pub(super) version: ContentHash,
    pub(super) offset: u64,
    pub(super) end_offset: u64,
}

pub(super) fn read(
    root: &BoundProjectRoot,
    path: &ProjectRelativePath,
    request: &Request,
    cancellation: &CancellationToken,
) -> Result<PageRead, PageError> {
    if cancellation.is_cancelled() {
        return Err(PageError::Cancelled);
    }
    let file = open_bound(root, path).map_err(|_| PageError::Read)?;
    read_file(file, request, cancellation)
}

pub(super) fn read_file(
    mut file: std::fs::File,
    request: &Request,
    cancellation: &CancellationToken,
) -> Result<PageRead, PageError> {
    if cancellation.is_cancelled() {
        return Err(PageError::Cancelled);
    }
    let before = file.metadata().map_err(|_| PageError::Read)?;
    if request.offset > before.len() {
        return Err(PageError::InvalidPage);
    }
    let (bytes, version) = scan(&mut file, before.len(), request, cancellation)?;
    let after = file.metadata().map_err(|_| PageError::Read)?;
    if before.len() != after.len()
        || before.modified().ok() != after.modified().ok()
        || request
            .version
            .as_ref()
            .is_some_and(|expected| expected.as_str() != version)
    {
        return Err(PageError::Changed);
    }
    let text = page_text(bytes)?;
    let end_offset = request.offset + text.len() as u64;
    let has_more = end_offset < before.len();
    if has_more && text.is_empty() {
        return Err(PageError::InvalidPage);
    }
    let hash = ContentHash::new(version.clone()).map_err(|_| PageError::Read)?;
    let page = Page {
        text,
        version,
        offset: request.offset,
        end_offset,
        total_bytes: before.len(),
        next_offset: has_more.then_some(end_offset),
        has_more,
        complete: request.offset == 0 && !has_more,
        consistency: "observed_content_not_atomic_snapshot",
    };
    let text = serde_json::to_string(&page).map_err(|_| PageError::Read)?;
    if text.len() > MAX_RESPONSE_BYTES {
        return Err(PageError::Read);
    }
    if cancellation.is_cancelled() {
        return Err(PageError::Cancelled);
    }
    Ok(PageRead {
        outcome: ToolOutcome::Success {
            content: vec![ContentBlock::Text { text }],
        },
        version: hash,
        offset: request.offset,
        end_offset,
    })
}

fn page_text(mut bytes: Vec<u8>) -> Result<String, PageError> {
    match std::str::from_utf8(&bytes) {
        Ok(_) => {}
        Err(error) if error.error_len().is_none() => bytes.truncate(error.valid_up_to()),
        Err(_) => return Err(PageError::InvalidPage),
    }
    String::from_utf8(bytes).map_err(|_| PageError::InvalidPage)
}

fn scan(
    file: &mut impl Read,
    length: u64,
    request: &Request,
    cancellation: &CancellationToken,
) -> Result<(Vec<u8>, String), PageError> {
    let mut buffer = [0_u8; 8192];
    let mut carry = 0;
    let mut position = 0_u64;
    let mut digest = Sha256::new();
    let mut page = Vec::with_capacity(request.max_bytes);
    let end = request.offset + request.max_bytes as u64;
    while position < length {
        if cancellation.is_cancelled() {
            return Err(PageError::Cancelled);
        }
        let available = usize::try_from((length - position).min((buffer.len() - carry) as u64))
            .map_err(|_| PageError::Read)?;
        let count = match file.read(&mut buffer[carry..carry + available]) {
            Ok(0) => return Err(PageError::Changed),
            Ok(count) => count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(PageError::Read),
        };
        let fresh = &buffer[carry..carry + count];
        digest.update(fresh);
        let start_in_chunk =
            usize::try_from(request.offset.saturating_sub(position).min(count as u64))
                .map_err(|_| PageError::Read)?;
        let end_in_chunk = usize::try_from(end.saturating_sub(position).min(count as u64))
            .map_err(|_| PageError::Read)?;
        if start_in_chunk < end_in_chunk {
            page.extend_from_slice(&fresh[start_in_chunk..end_in_chunk]);
        }
        position += count as u64;
        let valid = match std::str::from_utf8(&buffer[..carry + count]) {
            Ok(_) => carry + count,
            Err(error) if error.error_len().is_none() => error.valid_up_to(),
            Err(_) => return Err(PageError::InvalidUtf8),
        };
        let total = carry + count;
        buffer.copy_within(valid..total, 0);
        carry = total - valid;
    }
    if carry != 0 {
        return Err(PageError::InvalidUtf8);
    }
    let mut version = String::with_capacity(64);
    for byte in digest.finalize() {
        version.push(char::from(b"0123456789abcdef"[usize::from(byte >> 4)]));
        version.push(char::from(b"0123456789abcdef"[usize::from(byte & 15)]));
    }
    Ok((page, version))
}

#[cfg(test)]
mod tests;
