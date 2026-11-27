use crate::StoreError;
use hull_core::{Timestamp, TranscriptFragmentCursor, TranscriptJsonFragment};
use std::io::{Read, Seek, SeekFrom};

/// Reads one bounded UTF-8 fragment without materializing the serialized message.
pub(super) fn read_fragment(
    transaction: &rusqlite::Transaction<'_>,
    row_id: i64,
    position: TranscriptFragmentCursor,
    committed_at: Timestamp,
    max_bytes: usize,
) -> Result<TranscriptJsonFragment, StoreError> {
    // Every input byte can expand to six JSON bytes when the fragment itself is serialized.
    // Reserve room for the page and cursor metadata before choosing the raw read size.
    let capacity = max_bytes.saturating_sub(1024) / 6;
    if capacity < 4 {
        return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
    }
    let mut blob = transaction.blob_open(
        rusqlite::MAIN_DB,
        "transcripts",
        "message_json",
        row_id,
        true,
    )?;
    let total = u64::try_from(blob.len())
        .map_err(|_| StoreError::Persistence(crate::PersistenceError::MalformedRecord))?;
    if position.total_bytes != total || position.offset >= total {
        return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
    }
    blob.seek(SeekFrom::Start(position.offset))
        .map_err(|source| {
            StoreError::caused(
                StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                source,
            )
        })?;
    let remaining = usize::try_from(total - position.offset)
        .map_err(|_| StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
    let mut bytes = vec![0; remaining.min(capacity)];
    blob.read_exact(&mut bytes).map_err(|source| {
        StoreError::caused(
            StoreError::Persistence(crate::PersistenceError::MalformedRecord),
            source,
        )
    })?;
    let length = match std::str::from_utf8(&bytes) {
        Ok(_) => bytes.len(),
        Err(error) if error.error_len().is_none() => error.valid_up_to(),
        Err(_) => {
            return Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ));
        }
    };
    if length == 0 {
        return Err(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ));
    }
    bytes.truncate(length);
    let json = String::from_utf8(bytes)
        .map_err(|_| StoreError::Persistence(crate::PersistenceError::MalformedRecord))?;
    let end = position
        .offset
        .checked_add(
            u64::try_from(length)
                .map_err(|_| StoreError::Read(crate::ReadErrorKind::LimitExceeded))?,
        )
        .ok_or(StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
    Ok(TranscriptJsonFragment {
        sequence: position.sequence,
        message: position.message,
        offset: position.offset,
        total_bytes: total,
        json,
        final_fragment: end == total,
        committed_at: Some(committed_at),
    })
}
