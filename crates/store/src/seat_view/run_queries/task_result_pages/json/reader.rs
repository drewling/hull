use crate::StoreError;
use rusqlite::Transaction;
use std::io::{Read, Seek, SeekFrom};

const INPUT_BUFFER_BYTES: usize = 8192;
pub(super) const JSON_DEPTH_LIMIT: usize = 128;

pub(super) struct JsonReader<'connection> {
    blob: rusqlite::blob::Blob<'connection>,
    total: u64,
    buffer: [u8; INPUT_BUFFER_BYTES],
    buffer_len: usize,
    buffer_index: usize,
    position: u64,
}

impl<'connection> JsonReader<'connection> {
    pub(super) fn open(
        transaction: &'connection Transaction<'_>,
        row_id: i64,
        expected_length: u64,
        offset: u64,
    ) -> Result<Self, StoreError> {
        let mut blob = transaction.blob_open(
            rusqlite::MAIN_DB,
            "transcripts",
            "message_json",
            row_id,
            true,
        )?;
        let total = u64::try_from(blob.len())
            .map_err(|_| StoreError::Persistence(crate::PersistenceError::MalformedRecord))?;
        if total != expected_length || offset > total {
            return Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ));
        }
        blob.seek(SeekFrom::Start(offset)).map_err(|source| {
            StoreError::caused(
                StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                source,
            )
        })?;
        Ok(Self {
            blob,
            total,
            buffer: [0; INPUT_BUFFER_BYTES],
            buffer_len: 0,
            buffer_index: 0,
            position: offset,
        })
    }

    pub(super) const fn position(&self) -> u64 {
        self.position
    }

    pub(super) fn peek_byte(&mut self) -> Result<Option<u8>, StoreError> {
        if self.buffer_index == self.buffer_len {
            if self.position >= self.total {
                return Ok(None);
            }
            self.refill()?;
        }
        Ok(self.buffer.get(self.buffer_index).copied())
    }

    pub(super) fn take_byte(&mut self) -> Result<Option<u8>, StoreError> {
        let byte = self.peek_byte()?;
        if byte.is_some() {
            self.buffer_index += 1;
            self.position = self
                .position
                .checked_add(1)
                .ok_or(StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
        }
        Ok(byte)
    }

    fn required_byte(&mut self) -> Result<u8, StoreError> {
        self.take_byte()?.ok_or(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ))
    }

    fn refill(&mut self) -> Result<(), StoreError> {
        let count = self.blob.read(&mut self.buffer).map_err(|source| {
            StoreError::caused(
                StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                source,
            )
        })?;
        if count == 0 {
            return Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ));
        }
        self.buffer_len = count;
        self.buffer_index = 0;
        Ok(())
    }

    fn seek(&mut self, offset: u64) -> Result<(), StoreError> {
        if offset > self.total {
            return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
        }
        self.blob.seek(SeekFrom::Start(offset)).map_err(|source| {
            StoreError::caused(
                StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                source,
            )
        })?;
        self.buffer_len = 0;
        self.buffer_index = 0;
        self.position = offset;
        Ok(())
    }

    pub(super) fn read_text_chunk(
        &mut self,
        string_end: u64,
        max_bytes: usize,
    ) -> Result<String, StoreError> {
        if string_end < self.position || string_end > self.total || max_bytes == 0 {
            return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
        }
        let mut text = String::with_capacity(max_bytes);
        while self.position < string_end && text.len() < max_bytes {
            let character_start = self.position;
            let first = self.required_byte()?;
            if first == b'"' {
                return Err(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                ));
            }
            let character = self.decode_string_character(first)?;
            if text
                .len()
                .checked_add(character.len_utf8())
                .is_none_or(|length| length > max_bytes)
            {
                self.seek(character_start)?;
                break;
            }
            text.push(character);
        }
        Ok(text)
    }

    pub(super) fn decode_string_character(&mut self, first: u8) -> Result<char, StoreError> {
        match first {
            b'\\' => self.decode_escape(),
            0..=0x1f | b'"' => Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            )),
            0..=0x7f => Ok(char::from(first)),
            0xc2..=0xdf => self.decode_two_byte_character(first),
            0xe0..=0xef => self.decode_three_byte_character(first),
            0xf0..=0xf4 => self.decode_four_byte_character(first),
            _ => Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            )),
        }
    }

    fn decode_two_byte_character(&mut self, first: u8) -> Result<char, StoreError> {
        let second = self.continuation_byte(0x80, 0xbf)?;
        let codepoint = (u32::from(first & 0x1f) << 6) | u32::from(second & 0x3f);
        char::from_u32(codepoint).ok_or(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ))
    }

    fn decode_three_byte_character(&mut self, first: u8) -> Result<char, StoreError> {
        let (minimum, maximum) = match first {
            0xe0 => (0xa0, 0xbf),
            0xed => (0x80, 0x9f),
            _ => (0x80, 0xbf),
        };
        let second = self.continuation_byte(minimum, maximum)?;
        let third = self.continuation_byte(0x80, 0xbf)?;
        let codepoint = (u32::from(first & 0x0f) << 12)
            | (u32::from(second & 0x3f) << 6)
            | u32::from(third & 0x3f);
        char::from_u32(codepoint).ok_or(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ))
    }

    fn decode_four_byte_character(&mut self, first: u8) -> Result<char, StoreError> {
        let (minimum, maximum) = match first {
            0xf0 => (0x90, 0xbf),
            0xf4 => (0x80, 0x8f),
            _ => (0x80, 0xbf),
        };
        let second = self.continuation_byte(minimum, maximum)?;
        let third = self.continuation_byte(0x80, 0xbf)?;
        let fourth = self.continuation_byte(0x80, 0xbf)?;
        let codepoint = (u32::from(first & 0x07) << 18)
            | (u32::from(second & 0x3f) << 12)
            | (u32::from(third & 0x3f) << 6)
            | u32::from(fourth & 0x3f);
        char::from_u32(codepoint).ok_or(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ))
    }

    fn continuation_byte(&mut self, minimum: u8, maximum: u8) -> Result<u8, StoreError> {
        let byte = self.required_byte()?;
        if (minimum..=maximum).contains(&byte) {
            Ok(byte)
        } else {
            Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ))
        }
    }

    fn decode_escape(&mut self) -> Result<char, StoreError> {
        match self.required_byte()? {
            b'"' => Ok('"'),
            b'\\' => Ok('\\'),
            b'/' => Ok('/'),
            b'b' => Ok('\u{0008}'),
            b'f' => Ok('\u{000c}'),
            b'n' => Ok('\n'),
            b'r' => Ok('\r'),
            b't' => Ok('\t'),
            b'u' => self.decode_unicode_escape(),
            _ => Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            )),
        }
    }

    fn decode_unicode_escape(&mut self) -> Result<char, StoreError> {
        let first = u32::from(self.read_hex_quad()?);
        let codepoint = match first {
            0xd800..=0xdbff => {
                if self.required_byte()? != b'\\' || self.required_byte()? != b'u' {
                    return Err(StoreError::Persistence(
                        crate::PersistenceError::MalformedRecord,
                    ));
                }
                let second = u32::from(self.read_hex_quad()?);
                if !(0xdc00..=0xdfff).contains(&second) {
                    return Err(StoreError::Persistence(
                        crate::PersistenceError::MalformedRecord,
                    ));
                }
                0x10000 + ((first - 0xd800) << 10) + (second - 0xdc00)
            }
            0xdc00..=0xdfff => {
                return Err(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                ));
            }
            _ => first,
        };
        char::from_u32(codepoint).ok_or(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ))
    }

    fn read_hex_quad(&mut self) -> Result<u16, StoreError> {
        let mut value = 0_u16;
        for _ in 0..4 {
            let byte = self.required_byte()?;
            let digit = match byte {
                b'0'..=b'9' => u16::from(byte - b'0'),
                b'a'..=b'f' => 10 + u16::from(byte - b'a'),
                b'A'..=b'F' => 10 + u16::from(byte - b'A'),
                _ => {
                    return Err(StoreError::Persistence(
                        crate::PersistenceError::MalformedRecord,
                    ));
                }
            };
            value = value
                .checked_mul(16)
                .and_then(|value| value.checked_add(digit))
                .ok_or(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                ))?;
        }
        Ok(value)
    }
}
