use super::error;
use hull_core::{ContentHash, ProjectRelativePath, ToolOutcome};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    fs::File,
    io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::Path,
};
use tempfile::NamedTempFile;
use tokio_util::sync::CancellationToken;

pub(super) struct EditRequest {
    pub(super) expected_hash: ContentHash,
    pub(super) old: String,
    pub(super) new: String,
    pub(super) replace_all: bool,
}

struct Snapshot {
    file: NamedTempFile,
    hash: ContentHash,
    ending: &'static str,
}

struct MatchingText {
    reader: BufReader<File>,
    offsets: Option<BufReader<File>>,
    needle: Vec<u8>,
}

pub(super) fn stage(
    root: &Path,
    path: &ProjectRelativePath,
    request: &EditRequest,
    cancellation: &CancellationToken,
) -> Result<(File, usize), ToolOutcome> {
    let operation = || -> io::Result<Option<(File, usize)>> {
        let snapshot = snapshot(root, path, cancellation)?;
        if snapshot.hash != request.expected_hash {
            return Ok(None);
        }
        let replacement = request
            .new
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .replace('\n', snapshot.ending);
        let mut exact = MatchingText {
            reader: BufReader::new(snapshot.file.reopen()?),
            offsets: None,
            needle: request.old.as_bytes().to_vec(),
        };
        let staged = exact.replace(
            &snapshot.file,
            replacement.as_bytes(),
            request.replace_all,
            cancellation,
        )?;
        let mut normalized = normalize(&snapshot.file, cancellation)?;
        normalized.needle = normalize_needle(&request.old).into_bytes();
        let fallback = normalized.replace(
            &snapshot.file,
            replacement.as_bytes(),
            request.replace_all,
            cancellation,
        )?;
        let staged = if staged.1 == 0 {
            fallback
        } else if fallback.1 > staged.1 {
            (staged.0, 0)
        } else {
            staged
        };
        Ok(Some(staged))
    };
    match operation() {
        Ok(None) => Err(error(
            "file_changed",
            "file changed since you read it; read it again",
        )),
        Ok(Some((_, 0))) => Err(match_failed()),
        Ok(Some((_, count))) if !request.replace_all && count != 1 => Err(match_failed()),
        Ok(Some(staged)) => Ok(staged),
        Err(_) if cancellation.is_cancelled() => Err(ToolOutcome::Cancelled),
        Err(_) => Err(error(
            "edit_read_failed",
            "project file could not be staged as UTF-8 text",
        )),
    }
}

fn match_failed() -> ToolOutcome {
    error(
        "edit_match_failed",
        "old_string must match the file exactly once unless replace_all is true",
    )
}

fn snapshot(
    root: &Path,
    path: &ProjectRelativePath,
    cancellation: &CancellationToken,
) -> io::Result<Snapshot> {
    let mut source =
        crate::project_file_read::open_project_file(root, path).map_err(|_| invalid_data())?;
    let file = NamedTempFile::new()?;
    let mut output = BufWriter::new(file.reopen()?);
    let mut digest = Sha256::new();
    let mut buffer = [0_u8; 8192];
    let mut pending = Vec::new();
    let (mut crlf, mut cr, mut lf) = (0_u64, 0_u64, 0_u64);
    let mut previous = None;
    loop {
        ensure_running(cancellation)?;
        let count = source.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        let bytes = buffer.get(..count).ok_or_else(invalid_data)?;
        digest.update(bytes);
        output.write_all(bytes)?;
        pending.extend_from_slice(bytes);
        let valid = match std::str::from_utf8(&pending) {
            Ok(_) => pending.len(),
            Err(error) if error.error_len().is_none() => error.valid_up_to(),
            Err(_) => return Err(invalid_data()),
        };
        pending = pending.get(valid..).ok_or_else(invalid_data)?.to_vec();
        for byte in bytes {
            cr += u64::from(*byte == b'\r');
            lf += u64::from(*byte == b'\n');
            crlf += u64::from(*byte == b'\n' && previous == Some(b'\r'));
            previous = Some(*byte);
        }
    }
    if !pending.is_empty() {
        return Err(invalid_data());
    }
    output.flush()?;
    let mut encoded_hash = String::with_capacity(64);
    for byte in digest.finalize() {
        encoded_hash.push(char::from(b"0123456789abcdef"[usize::from(byte >> 4)]));
        encoded_hash.push(char::from(b"0123456789abcdef"[usize::from(byte & 15)]));
    }
    let hash = ContentHash::new(encoded_hash).map_err(|_| invalid_data())?;
    let ending = if crlf > 0 && crlf >= lf - crlf && crlf >= cr - crlf {
        "\r\n"
    } else if cr > lf {
        "\r"
    } else {
        "\n"
    };
    Ok(Snapshot { file, hash, ending })
}

fn normalize_needle(needle: &str) -> String {
    needle
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .split('\n')
        .map(|line| line.trim_end_matches([' ', '\t']))
        .collect::<Vec<_>>()
        .join("\n")
}

fn normalize(source: &NamedTempFile, cancellation: &CancellationToken) -> io::Result<MatchingText> {
    let mut text = BufWriter::new(tempfile::tempfile()?);
    let mut offsets = BufWriter::new(tempfile::tempfile()?);
    let mut original = source.reopen()?;
    let mut bytes = BufReader::new(source.reopen()?)
        .bytes()
        .enumerate()
        .peekable();
    let (mut previous_end, mut trailing) = (0_u64, 0_u64);
    while let Some((index, byte)) = bytes.next() {
        ensure_running(cancellation)?;
        let byte = byte?;
        let mut end = index as u64 + 1;
        if matches!(byte, b' ' | b'\t') {
            trailing += 1;
            continue;
        }
        let output = if matches!(byte, b'\r' | b'\n') {
            if byte == b'\r'
                && bytes
                    .peek()
                    .is_some_and(|(_, next)| matches!(next, Ok(b'\n')))
            {
                bytes.next().ok_or_else(invalid_data)?.1?;
                end += 1;
            }
            b'\n'
        } else {
            if trailing > 0 {
                append_whitespace(
                    &mut original,
                    &mut text,
                    &mut offsets,
                    previous_end..end - 1,
                    cancellation,
                )?;
                previous_end += trailing;
            }
            byte
        };
        text.write_all(&[output])?;
        write_offset_delta(&mut offsets, end - previous_end)?;
        previous_end = end;
        trailing = 0;
    }
    text.rewind()?;
    offsets.rewind()?;
    Ok(MatchingText {
        reader: BufReader::new(text.into_inner().map_err(|error| error.into_error())?),
        offsets: Some(BufReader::new(
            offsets.into_inner().map_err(|error| error.into_error())?,
        )),
        needle: Vec::new(),
    })
}

fn append_whitespace(
    original: &mut File,
    text: &mut BufWriter<File>,
    offsets: &mut BufWriter<File>,
    range: std::ops::Range<u64>,
    cancellation: &CancellationToken,
) -> io::Result<()> {
    original.seek(SeekFrom::Start(range.start))?;
    let mut remaining = range.end - range.start;
    let deltas = [1; 8192];
    let mut buffer = [0; 8192];
    while remaining > 0 {
        ensure_running(cancellation)?;
        let count = remaining.min(deltas.len() as u64) as usize;
        let bytes = buffer.get_mut(..count).ok_or_else(invalid_data)?;
        original.read_exact(bytes)?;
        text.write_all(bytes)?;
        offsets.write_all(deltas.get(..count).ok_or_else(invalid_data)?)?;
        remaining -= count as u64;
    }
    Ok(())
}

fn write_offset_delta(output: &mut impl Write, mut delta: u64) -> io::Result<()> {
    while delta >= 128 {
        output.write_all(&[(delta as u8 & 0x7f) | 0x80])?;
        delta >>= 7;
    }
    output.write_all(&[delta as u8])
}

impl MatchingText {
    fn replace(
        &mut self,
        source: &NamedTempFile,
        replacement: &[u8],
        replace_all: bool,
        cancellation: &CancellationToken,
    ) -> io::Result<(File, usize)> {
        let mut original = BufReader::new(source.reopen()?);
        let mut output = BufWriter::new(tempfile::tempfile()?);
        let prefix = prefix_table(&self.needle);
        let (mut matched, mut count, mut cursor) = (0_usize, 0_usize, 0_u64);
        let mut boundaries = VecDeque::from([0_u64]);
        let mut source_end = 0_u64;
        if !self.needle.is_empty() {
            for (index, byte) in self.reader.by_ref().bytes().enumerate() {
                ensure_running(cancellation)?;
                let byte = byte?;
                if let Some(offsets) = self.offsets.as_mut() {
                    source_end = source_end
                        .checked_add(read_offset_delta(offsets)?)
                        .ok_or_else(invalid_data)?;
                    boundaries.push_back(source_end);
                    if boundaries.len() > self.needle.len() + 1 {
                        boundaries.pop_front();
                    }
                }
                while matched > 0 && self.needle.get(matched) != Some(&byte) {
                    matched = *prefix.get(matched - 1).ok_or_else(invalid_data)?;
                }
                if self.needle.get(matched) == Some(&byte) {
                    matched += 1;
                }
                if matched != self.needle.len() {
                    continue;
                }
                count += 1;
                if !replace_all && count > 1 {
                    break;
                }
                let end = index as u64 + 1;
                let start = end - self.needle.len() as u64;
                let (start, end) = match self.offsets.as_ref() {
                    Some(_) => (*boundaries.front().ok_or_else(invalid_data)?, source_end),
                    None => (start, end),
                };
                io::copy(&mut original.by_ref().take(start - cursor), &mut output)?;
                output.write_all(replacement)?;
                original.seek(SeekFrom::Start(end))?;
                cursor = end;
                matched = if replace_all {
                    0
                } else {
                    *prefix.get(matched - 1).ok_or_else(invalid_data)?
                };
            }
        }
        io::copy(&mut original, &mut output)?;
        output.rewind()?;
        Ok((
            output.into_inner().map_err(|error| error.into_error())?,
            count,
        ))
    }
}

fn prefix_table(needle: &[u8]) -> Vec<usize> {
    let mut prefix = vec![0; needle.len()];
    let mut matched = 0;
    for (index, byte) in needle.iter().enumerate().skip(1) {
        while matched > 0 && needle.get(matched) != Some(byte) {
            matched = prefix.get(matched - 1).copied().unwrap_or_default();
        }
        if needle.get(matched) == Some(byte) {
            matched += 1;
        }
        if let Some(entry) = prefix.get_mut(index) {
            *entry = matched;
        }
    }
    prefix
}

fn read_offset_delta(input: &mut impl Read) -> io::Result<u64> {
    let mut delta = 0_u64;
    for shift in (0..64).step_by(7) {
        let mut byte = [0];
        input.read_exact(&mut byte)?;
        let byte = byte.first().copied().ok_or_else(invalid_data)?;
        if shift == 63 && byte > 1 {
            return Err(invalid_data());
        }
        delta |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(delta);
        }
    }
    Err(invalid_data())
}

fn ensure_running(cancellation: &CancellationToken) -> io::Result<()> {
    if cancellation.is_cancelled() {
        Err(io::Error::from(io::ErrorKind::Interrupted))
    } else {
        Ok(())
    }
}

fn invalid_data() -> io::Error {
    io::Error::from(io::ErrorKind::InvalidData)
}
