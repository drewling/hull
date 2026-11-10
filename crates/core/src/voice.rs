use std::fmt;

/// Local dictation text, bounded and redacted from `Debug` so a transcript never reaches a log.
#[derive(Clone, Eq, PartialEq)]
pub struct TranscriptText(String);

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum InvalidTranscriptText {
    #[error("transcript text must not be empty")]
    Empty,
    #[error("transcript text exceeds its byte limit")]
    TooLong,
    #[error("transcript byte limit cannot be represented on this platform")]
    LimitUnrepresentable,
}

impl TranscriptText {
    /// Creates non-empty transcript text bounded by the current session limit.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidTranscriptText::Empty`] for empty text or
    /// [`InvalidTranscriptText::TooLong`] when the UTF-8 byte length exceeds `max_bytes`.
    pub fn new(value: impl Into<String>, max_bytes: u64) -> Result<Self, InvalidTranscriptText> {
        let value = value.into();
        if value.is_empty() {
            return Err(InvalidTranscriptText::Empty);
        }
        let max_bytes =
            usize::try_from(max_bytes).map_err(|_| InvalidTranscriptText::LimitUnrepresentable)?;
        if value.len() > max_bytes {
            return Err(InvalidTranscriptText::TooLong);
        }
        Ok(Self(value))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for TranscriptText {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("TranscriptText([REDACTED])")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcript_text_enforces_nonempty_byte_bound_and_redacts_debug() {
        assert_eq!(
            TranscriptText::new("", 5),
            Err(InvalidTranscriptText::Empty)
        );
        assert_eq!(
            TranscriptText::new("hello!", 5),
            Err(InvalidTranscriptText::TooLong)
        );
        let text = TranscriptText::new("private transcript", 32).unwrap();
        assert_eq!(text.as_str(), "private transcript");
        assert_eq!(format!("{text:?}"), "TranscriptText([REDACTED])");
    }

    #[test]
    fn transcript_text_counts_utf8_bytes_at_the_exact_boundary() {
        assert_eq!(TranscriptText::new("é", 2).unwrap().as_str(), "é");
        assert_eq!(
            TranscriptText::new("éa", 2),
            Err(InvalidTranscriptText::TooLong)
        );
    }
}
