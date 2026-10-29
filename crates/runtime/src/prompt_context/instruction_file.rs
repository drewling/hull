use super::{LoadedText, MAX_INSTRUCTION_BYTES, context_source_error};
use crate::RuntimeError;
use hull_core::ContentHash;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use tokio::io::AsyncReadExt;

// Full pinned-source verification is bounded separately from the visible prompt budget.
const MAX_SOURCE_BYTES: u64 = 1024 * 1024;
const READ_CHUNK_BYTES: usize = 8192;

async fn open_regular_source(path: &Path) -> Result<tokio::fs::File, RuntimeError> {
    let metadata = tokio::fs::metadata(path)
        .await
        .map_err(context_source_error)?;
    validate_source(path, &metadata)?;
    let mut options = tokio::fs::OpenOptions::new();
    options.read(true);
    // Reject a replaced final symlink and avoid blocking on a FIFO substituted after stat.
    #[cfg(unix)]
    options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    let file = options.open(path).await.map_err(context_source_error)?;
    validate_source(path, &file.metadata().await.map_err(context_source_error)?)?;
    Ok(file)
}

fn validate_source(path: &Path, metadata: &std::fs::Metadata) -> Result<(), RuntimeError> {
    if !metadata.is_file() || metadata.len() > MAX_SOURCE_BYTES {
        return Err(RuntimeError::PromptInstructionSourceLimit(
            path.to_path_buf(),
        ));
    }
    Ok(())
}

pub(super) async fn read_instruction_file(
    canonical: PathBuf,
    expected_hash: Option<&ContentHash>,
    budget: &mut usize,
) -> Result<LoadedText, RuntimeError> {
    let remaining = MAX_INSTRUCTION_BYTES.saturating_sub(*budget);
    let mut file = open_regular_source(&canonical).await?;
    let mut visible = Vec::with_capacity(remaining.min(READ_CHUNK_BYTES));
    let mut buffer = vec![0u8; READ_CHUNK_BYTES];
    let mut hasher = Sha256::new();
    let mut total_read = 0u64;
    let mut truncated = false;
    loop {
        // At the limit, read one byte to distinguish EOF from concurrent growth.
        let read_limit =
            usize::try_from((MAX_SOURCE_BYTES - total_read + 1).min(READ_CHUNK_BYTES as u64))
                .unwrap_or(READ_CHUNK_BYTES);
        let read = file
            .read(&mut buffer[..read_limit])
            .await
            .map_err(context_source_error)?;
        if read == 0 {
            break;
        }
        total_read += read as u64;
        if total_read > MAX_SOURCE_BYTES {
            return Err(RuntimeError::PromptInstructionSourceLimit(canonical));
        }
        if expected_hash.is_some() {
            hasher.update(&buffer[..read]);
        }
        let copied = read.min(remaining.saturating_sub(visible.len()));
        visible.extend_from_slice(&buffer[..copied]);
        if copied < read {
            truncated = true;
            if expected_hash.is_none() {
                break;
            }
        }
    }
    if let Some(expected) = expected_hash {
        verify_hash(hasher, expected)?;
    }
    let text = decode_visible(visible, truncated)?;
    *budget = budget.saturating_add(text.len());
    Ok(LoadedText {
        path: canonical,
        text,
        truncated,
    })
}

fn verify_hash(hasher: Sha256, expected: &ContentHash) -> Result<(), RuntimeError> {
    let mut digest = String::with_capacity(64);
    for byte in hasher.finalize() {
        digest.push(char::from(b"0123456789abcdef"[(byte >> 4) as usize]));
        digest.push(char::from(b"0123456789abcdef"[(byte & 0x0f) as usize]));
    }
    let actual = ContentHash::new(digest).map_err(|_| RuntimeError::ContextSourceUnavailable)?;
    if &actual != expected {
        return Err(RuntimeError::ContextSourceUnavailable);
    }
    Ok(())
}

fn decode_visible(visible: Vec<u8>, truncated: bool) -> Result<String, RuntimeError> {
    match String::from_utf8(visible) {
        Ok(text) => Ok(text),
        Err(error) if truncated && error.utf8_error().error_len().is_none() => {
            let valid = error.utf8_error().valid_up_to();
            String::from_utf8(error.into_bytes()[..valid].to_vec())
                .map_err(|_| RuntimeError::ContextSourceUnavailable)
        }
        Err(_) => Err(RuntimeError::ContextSourceUnavailable),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn pinned_source_over_full_hash_limit_is_rejected_before_reading() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("seat.md");
        let file = tokio::fs::File::create(&path).await.unwrap();
        file.set_len(MAX_SOURCE_BYTES + 1).await.unwrap();
        let expected = ContentHash::sha256(b"not consulted");
        assert!(matches!(
            read_instruction_file(path, Some(&expected), &mut 0).await,
            Err(RuntimeError::PromptInstructionSourceLimit(_))
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn instruction_fifo_is_rejected_without_waiting_for_a_writer() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("AGENTS.md");
        let name = CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: name is a valid NUL-terminated path owned for the call.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            read_instruction_file(path, None, &mut 0),
        )
        .await
        .unwrap();
        assert!(matches!(
            result,
            Err(RuntimeError::PromptInstructionSourceLimit(_))
        ));
    }
}
