use std::fmt;

const MAX_SSE_LINE_BYTES: usize = 1024 * 1024;
const MAX_SSE_EVENT_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SseError {
    InvalidUtf8,
    EventTooLarge,
    LineTooLarge,
    TruncatedEvent,
}

impl fmt::Display for SseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidUtf8 => "SSE field is not valid UTF-8",
            Self::EventTooLarge => "SSE event exceeds the size limit",
            Self::LineTooLarge => "SSE line exceeds the size limit",
            Self::TruncatedEvent => "SSE stream ended before an event boundary",
        })
    }
}

impl std::error::Error for SseError {}

/// Incremental SSE framing decoder. Data is emitted only after a blank line
/// boundary, so an incomplete terminal event cannot be mistaken for completion.
#[derive(Debug, Default)]
pub struct SseDecoder {
    pending: Vec<u8>,
    data: String,
    has_data: bool,
    skip_lf: bool,
}

impl SseDecoder {
    /// Add an arbitrary network chunk and return all complete SSE data events.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid UTF-8, oversized lines/events, or malformed
    /// stream data.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<String>, SseError> {
        let chunk = if self.skip_lf {
            self.skip_lf = false;
            chunk.strip_prefix(b"\n").unwrap_or(chunk)
        } else {
            chunk
        };
        self.pending.extend_from_slice(chunk);

        let mut events = Vec::new();
        loop {
            let Some((index, delimiter)) = self
                .pending
                .iter()
                .enumerate()
                .find(|(_, byte)| **byte == b'\n' || **byte == b'\r')
                .map(|(index, byte)| (index, *byte))
            else {
                if self.pending.len() > MAX_SSE_LINE_BYTES {
                    return Err(SseError::LineTooLarge);
                }
                break;
            };

            if index > MAX_SSE_LINE_BYTES {
                return Err(SseError::LineTooLarge);
            }
            let line = self.pending.drain(..index).collect::<Vec<_>>();
            self.pending.drain(..1);
            if delimiter == b'\r' {
                if self.pending.first() == Some(&b'\n') {
                    self.pending.drain(..1);
                } else if self.pending.is_empty() {
                    self.skip_lf = true;
                }
            }
            self.process_line(&line, &mut events)?;
        }
        Ok(events)
    }

    /// Reject an unterminated data event at end of the HTTP body.
    ///
    /// # Errors
    ///
    /// Returns [`SseError::TruncatedEvent`] if the stream ends mid-event.
    pub fn finish(&self) -> Result<(), SseError> {
        if self.has_data || !self.pending.is_empty() {
            Err(SseError::TruncatedEvent)
        } else {
            Ok(())
        }
    }

    fn process_line(&mut self, bytes: &[u8], events: &mut Vec<String>) -> Result<(), SseError> {
        if bytes.is_empty() {
            if self.has_data {
                events.push(std::mem::take(&mut self.data));
                self.has_data = false;
            }
            return Ok(());
        }

        if bytes.first() == Some(&b':') {
            return Ok(());
        }

        let line = std::str::from_utf8(bytes).map_err(|_| SseError::InvalidUtf8)?;
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        if field != "data" {
            return Ok(());
        }

        let value = value.strip_prefix(' ').unwrap_or(value);
        let added_bytes = value.len() + usize::from(self.has_data);
        if self.data.len().saturating_add(added_bytes) > MAX_SSE_EVENT_BYTES {
            return Err(SseError::EventTooLarge);
        }
        if self.has_data {
            self.data.push('\n');
        }
        self.data.push_str(value);
        self.has_data = true;
        Ok(())
    }
}
