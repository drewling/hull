use super::error;
use hull_core::{ContentHash, ProjectRelativePath, ToolOutcome};
use sha2::{Digest, Sha256};
use std::{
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
        let staged = if staged.1 == 0 {
            drop(staged);
            let mut normalized = normalize(&snapshot.file, cancellation)?;
            normalized.needle = normalize_needle(&request.old).into_bytes();
            normalized.replace(
                &snapshot.file,
                replacement.as_bytes(),
                request.replace_all,
                cancellation,
            )?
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
    let hash = ContentHash::new(format!("{:x}", digest.finalize())).map_err(|_| invalid_data())?;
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
    offsets.write_all(&0_u64.to_le_bytes())?;
    let (mut length, mut trailing) = (0_u64, 0_u64);
    let mut previous = None;
    for (index, byte) in BufReader::new(source.reopen()?).bytes().enumerate() {
        ensure_running(cancellation)?;
        let byte = byte?;
        let end = index as u64 + 1;
        if byte == b'\n' && previous == Some(b'\r') {
            offsets.seek(SeekFrom::Current(-8))?;
            offsets.write_all(&end.to_le_bytes())?;
        } else {
            let output = if matches!(byte, b'\r' | b'\n') {
                length -= trailing;
                truncate(&mut text, length)?;
                truncate(&mut offsets, (length + 1) * 8)?;
                trailing = 0;
                b'\n'
            } else {
                trailing = if matches!(byte, b' ' | b'\t') {
                    trailing + 1
                } else {
                    0
                };
                byte
            };
            text.write_all(&[output])?;
            offsets.write_all(&end.to_le_bytes())?;
            length += 1;
        }
        previous = Some(byte);
    }
    truncate(&mut text, length - trailing)?;
    truncate(&mut offsets, (length - trailing + 1) * 8)?;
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

fn truncate(output: &mut BufWriter<File>, length: u64) -> io::Result<()> {
    output.seek(SeekFrom::Start(length))?;
    output.get_ref().set_len(length)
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
        if !self.needle.is_empty() {
            for (index, byte) in self.reader.by_ref().bytes().enumerate() {
                ensure_running(cancellation)?;
                let byte = byte?;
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
                let (start, end) = match self.offsets.as_mut() {
                    Some(offsets) => (source_offset(offsets, start)?, source_offset(offsets, end)?),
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

fn source_offset(offsets: &mut BufReader<File>, position: u64) -> io::Result<u64> {
    offsets.seek(SeekFrom::Start(
        position.checked_mul(8).ok_or_else(invalid_data)?,
    ))?;
    let mut bytes = [0; 8];
    offsets.read_exact(&mut bytes)?;
    Ok(u64::from_le_bytes(bytes))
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
