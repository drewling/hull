use crate::{StoreError, work_snapshot::MAX_WORK_EVIDENCE_BYTES};
use hull_core::ArtifactRef;
use rusqlite::{Transaction, blob::Blob};

const SPAN_BYTES: usize = 8;

// Keep the canonical JSON array for snapshots. Each index entry addresses one
// serialized reference without reparsing the array on a continuation.
pub(super) fn encode(evidence: &[ArtifactRef]) -> Result<(String, Vec<u8>), StoreError> {
    let mut json = Vec::from(b"[".as_slice());
    let mut index = Vec::new();
    for (ordinal, artifact) in evidence.iter().enumerate() {
        if ordinal > 0 {
            json.push(b',');
        }
        let start = json.len();
        serde_json::to_writer(&mut json, artifact)?;
        let length = json.len() - start;
        if length > MAX_WORK_EVIDENCE_BYTES {
            return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
        }
        index.extend_from_slice(&span_word(start)?);
        index.extend_from_slice(&span_word(length)?);
    }
    json.push(b']');
    let json = String::from_utf8(json).map_err(|source| {
        StoreError::caused(
            StoreError::Persistence(crate::PersistenceError::MalformedRecord),
            source,
        )
    })?;
    Ok((json, index))
}

fn span_word(value: usize) -> Result<[u8; 4], StoreError> {
    Ok(u32::try_from(value)
        .map_err(|_| StoreError::Read(crate::ReadErrorKind::LimitExceeded))?
        .to_le_bytes())
}

pub(super) fn read_page(
    transaction: &Transaction<'_>,
    row: i64,
    columns: (&str, &str),
    offset: u64,
    limit: usize,
) -> Result<(Vec<ArtifactRef>, u64), StoreError> {
    let index = transaction.blob_open(rusqlite::MAIN_DB, "tasks", columns.1, row, true)?;
    if !index.len().is_multiple_of(SPAN_BYTES) {
        return Err(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ));
    }
    let total = index.len() / SPAN_BYTES;
    let total_count = u64::try_from(total)
        .map_err(|_| StoreError::Persistence(crate::PersistenceError::MalformedRecord))?;
    let json = transaction.blob_open(rusqlite::MAIN_DB, "tasks", columns.0, row, true)?;
    if (total == 0) != (json.len() == 2) {
        return Err(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ));
    }
    if offset >= total_count {
        return Ok((Vec::new(), total_count));
    }
    let start = usize::try_from(offset)
        .map_err(|_| StoreError::Read(crate::ReadErrorKind::InvalidCursor))?;
    let end = start + (total - start).min(limit);
    let evidence = (start..end)
        .map(|ordinal| read_reference(&json, &index, ordinal))
        .collect::<Result<Vec<_>, _>>()?;
    Ok((evidence, total_count))
}

fn read_reference(
    json: &Blob<'_>,
    index: &Blob<'_>,
    ordinal: usize,
) -> Result<ArtifactRef, StoreError> {
    let mut span = [0; SPAN_BYTES];
    index.read_at_exact(&mut span, ordinal * SPAN_BYTES)?;
    let (start, length) = span.split_at(4);
    let read_word = |word: &[u8]| -> Result<usize, StoreError> {
        let bytes = word
            .try_into()
            .map_err(|_| StoreError::Persistence(crate::PersistenceError::MalformedRecord))?;
        usize::try_from(u32::from_le_bytes(bytes))
            .map_err(|_| StoreError::Persistence(crate::PersistenceError::MalformedRecord))
    };
    let start = read_word(start)?;
    let length = read_word(length)?;
    if length > MAX_WORK_EVIDENCE_BYTES {
        return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
    }
    if start == 0
        || length == 0
        || start
            .checked_add(length)
            .is_none_or(|end| end >= json.len())
    {
        return Err(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ));
    }
    let mut encoded = vec![0; length];
    json.read_at_exact(&mut encoded, start)?;
    serde_json::from_slice(&encoded).map_err(|source| {
        StoreError::caused(
            StoreError::Persistence(crate::PersistenceError::MalformedRecord),
            source,
        )
    })
}
