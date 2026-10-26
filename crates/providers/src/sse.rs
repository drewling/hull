use std::fmt;

const MAX_SSE_LINE_BYTES: usize = 1024 * 1024;
const MAX_SSE_EVENT_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SseError {
    InvalidUtf8,
    InvalidUtf8Source(std::str::Utf8Error),
    EventTooLarge,
    LineTooLarge,
    TruncatedEvent,
}

impl fmt::Display for SseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidUtf8 | Self::InvalidUtf8Source(_) => "SSE field is not valid UTF-8",
            Self::EventTooLarge => "SSE event exceeds the size limit",
            Self::LineTooLarge => "SSE line exceeds the size limit",
            Self::TruncatedEvent => "SSE stream ended before an event boundary",
        })
    }
}

impl std::error::Error for SseError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidUtf8Source(source) => Some(source),
            Self::InvalidUtf8 | Self::EventTooLarge | Self::LineTooLarge | Self::TruncatedEvent => {
                None
            }
        }
    }
}

/// Incremental SSE framing decoder. Data is emitted only after a blank line
/// boundary, so an incomplete terminal event cannot be mistaken for completion.
#[derive(Debug, Default)]
pub struct SseDecoder {
    pending: Vec<u8>,
    data: String,
    has_data: bool,
    skip_lf: bool,
    first_line_seen: bool,
}

impl SseDecoder {
    /// Add an arbitrary network chunk and return all complete SSE data events.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid UTF-8 or oversized lines/events. After an
    /// error, abandon this decoder and its response stream.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<String>, SseError> {
        let chunk = if self.skip_lf {
            if chunk.is_empty() {
                chunk
            } else {
                self.skip_lf = false;
                chunk.strip_prefix(b"\n").unwrap_or(chunk)
            }
        } else {
            chunk
        };
        self.pending.extend_from_slice(chunk);

        let mut events = Vec::new();
        let mut consumed = 0;
        loop {
            let Some(relative_index) = self.pending[consumed..]
                .iter()
                .position(|byte| *byte == b'\n' || *byte == b'\r')
            else {
                if self.pending.len() - consumed > MAX_SSE_LINE_BYTES {
                    return Err(SseError::LineTooLarge);
                }
                break;
            };

            let index = consumed + relative_index;
            if index - consumed > MAX_SSE_LINE_BYTES {
                return Err(SseError::LineTooLarge);
            }
            let delimiter = self.pending[index];
            let first_line = !self.first_line_seen;
            self.first_line_seen = true;
            Self::process_line(
                &mut self.data,
                &mut self.has_data,
                &self.pending[consumed..index],
                first_line,
                &mut events,
            )?;
            consumed = index + 1;
            if delimiter == b'\r' {
                if self.pending.get(consumed) == Some(&b'\n') {
                    consumed += 1;
                } else if consumed == self.pending.len() {
                    self.skip_lf = true;
                }
            }
        }
        if consumed > 0 {
            self.pending.drain(..consumed);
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

    fn process_line(
        data: &mut String,
        has_data: &mut bool,
        bytes: &[u8],
        first_line: bool,
        events: &mut Vec<String>,
    ) -> Result<(), SseError> {
        let bytes = if first_line {
            bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes)
        } else {
            bytes
        };
        if bytes.is_empty() {
            if *has_data {
                events.push(std::mem::take(data));
                *has_data = false;
            }
            return Ok(());
        }

        if bytes.first() == Some(&b':') {
            return Ok(());
        }

        let line = std::str::from_utf8(bytes).map_err(SseError::InvalidUtf8Source)?;
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        if field != "data" {
            return Ok(());
        }

        let value = value.strip_prefix(' ').unwrap_or(value);
        let added_bytes = value.len() + usize::from(*has_data);
        if data.len().saturating_add(added_bytes) > MAX_SSE_EVENT_BYTES {
            return Err(SseError::EventTooLarge);
        }
        if *has_data {
            data.push('\n');
        }
        data.push_str(value);
        *has_data = true;
        Ok(())
    }
}
