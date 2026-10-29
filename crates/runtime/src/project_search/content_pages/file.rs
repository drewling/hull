use super::{FilePosition, PageError, Request, Segment};
use crate::project_file_read::open_project_file;
use grep_regex::RegexMatcherBuilder;
use grep_searcher::{SearcherBuilder, sinks};
use hull_core::ProjectRelativePath;
use sha2::{Digest, Sha256};
use std::{
    fmt::Write as _,
    fs::File,
    io::{Read, Seek},
    path::Path,
};
use tokio_util::sync::CancellationToken;

pub(super) fn search(
    request: &Request<'_>,
    root: &Path,
    path: &str,
    resume: Option<&FilePosition>,
) -> Result<(Vec<Segment>, Option<FilePosition>), PageError> {
    let relative = ProjectRelativePath::new(path).map_err(|_| PageError::StaleCursor)?;
    let mut file = open_project_file(root, &relative).map_err(|_| PageError::Failed)?;
    let version = hash(&mut file, request.cancellation)?;
    if resume.is_some_and(|position| position.version != version || position.line == 0) {
        return Err(PageError::StaleCursor);
    }
    let matcher = RegexMatcherBuilder::new()
        .case_insensitive(request.case_insensitive)
        .build(request.pattern)
        .map_err(|_| PageError::Failed)?;
    file.rewind().map_err(|_| PageError::Failed)?;
    let mut result = Collector {
        path,
        version: &version,
        resume,
        segments: Vec::new(),
        next: None,
        bytes: 0,
        limit: request.limit,
        seen_resume: resume.is_none(),
    };
    SearcherBuilder::new()
        .line_number(true)
        .bom_sniffing(false)
        .heap_limit(Some(8 * 1024 * 1024))
        .build()
        .search_reader(
            &matcher,
            CancelReader {
                file: &mut file,
                cancellation: request.cancellation,
            },
            sinks::UTF8(|line, text| {
                if request.cancellation.is_cancelled() {
                    return Err(std::io::Error::other("search cancelled"));
                }
                result
                    .accept(line, text)
                    .map_err(|_| std::io::Error::other("invalid content position"))
            }),
        )
        .map_err(|_| {
            if request.cancellation.is_cancelled() {
                PageError::Cancelled
            } else {
                PageError::Failed
            }
        })?;
    if !result.seen_resume {
        return Err(PageError::StaleCursor);
    }
    if version != hash(&mut file, request.cancellation)? {
        return Err(PageError::StaleCursor);
    }
    Ok((result.segments, result.next))
}

struct Collector<'a> {
    path: &'a str,
    version: &'a str,
    resume: Option<&'a FilePosition>,
    segments: Vec<Segment>,
    next: Option<FilePosition>,
    bytes: usize,
    limit: usize,
    seen_resume: bool,
}

impl Collector<'_> {
    fn accept(&mut self, line: u64, text: &str) -> Result<bool, PageError> {
        if self.resume.is_some_and(|position| line < position.line) {
            return Ok(true);
        }
        let mut start = 0;
        if let Some(position) = self.resume.filter(|position| line == position.line) {
            if position.byte_in_line >= text.len() || !text.is_char_boundary(position.byte_in_line)
            {
                return Err(PageError::StaleCursor);
            }
            start = position.byte_in_line;
            self.seen_resume = true;
        }
        while start < text.len() {
            let mut end = (start + 4096).min(text.len());
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            let segment = Segment {
                path: self.path.into(),
                version: self.version.into(),
                line,
                byte_in_line: start,
                text: text[start..end].into(),
                line_has_more: end < text.len(),
            };
            let bytes = serde_json::to_vec(&segment)
                .map_err(|_| PageError::Failed)?
                .len();
            if bytes > 65536 {
                return Err(PageError::Failed);
            }
            if self.segments.len() >= self.limit || self.bytes + bytes > 65536 {
                self.next = Some(FilePosition {
                    path: self.path.into(),
                    version: self.version.into(),
                    line,
                    byte_in_line: start,
                });
                return Ok(false);
            }
            self.bytes += bytes;
            self.segments.push(segment);
            start = end;
        }
        Ok(true)
    }
}

struct CancelReader<'a> {
    file: &'a mut File,
    cancellation: &'a CancellationToken,
}

impl Read for CancelReader<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        if self.cancellation.is_cancelled() {
            return Err(std::io::Error::other("search cancelled"));
        }
        self.file.read(bytes)
    }
}

fn hash(file: &mut File, cancellation: &CancellationToken) -> Result<String, PageError> {
    file.rewind().map_err(|_| PageError::Failed)?;
    let mut reader = CancelReader { file, cancellation };
    let mut digest = Sha256::new();
    let mut buffer = vec![0u8; 65536];
    loop {
        let count = reader.read(&mut buffer).map_err(|_| {
            if cancellation.is_cancelled() {
                PageError::Cancelled
            } else {
                PageError::Failed
            }
        })?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    let mut version = String::with_capacity(64);
    for byte in digest.finalize() {
        write!(version, "{byte:02x}").map_err(|_| PageError::Failed)?;
    }
    Ok(version)
}
