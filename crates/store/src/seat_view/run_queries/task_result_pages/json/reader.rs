use crate::StoreError;
use rusqlite::Transaction;
use std::io::{Read, Seek, SeekFrom};

const INPUT_BUFFER_BYTES: usize = 8192;
const JSON_DEPTH_LIMIT: usize = 128;
const STRING_CAPTURE_BYTES: usize = 64;

pub(super) struct JsonString {
    pub(super) captured: Option<String>,
    pub(super) raw_start: u64,
    pub(super) raw_end: u64,
    pub(super) byte_length: u64,
    pub(super) has_non_whitespace: bool,
}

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
        let total = u64::try_from(blob.len()).map_err(|_| StoreError::MalformedRecord)?;
        if total != expected_length || offset > total {
            return Err(StoreError::MalformedRecord);
        }
        blob.seek(SeekFrom::Start(offset))
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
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
                .ok_or(StoreError::LimitExceeded)?;
        }
        Ok(byte)
    }

    fn required_byte(&mut self) -> Result<u8, StoreError> {
        self.take_byte()?.ok_or(StoreError::MalformedRecord)
    }

    fn refill(&mut self) -> Result<(), StoreError> {
        let count = self
            .blob
            .read(&mut self.buffer)
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
        if count == 0 {
            return Err(StoreError::MalformedRecord);
        }
        self.buffer_len = count;
        self.buffer_index = 0;
        Ok(())
    }

    fn seek(&mut self, offset: u64) -> Result<(), StoreError> {
        if offset > self.total {
            return Err(StoreError::InvalidTranscriptCursor);
        }
        self.blob
            .seek(SeekFrom::Start(offset))
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
        self.buffer_len = 0;
        self.buffer_index = 0;
        self.position = offset;
        Ok(())
    }

    pub(super) fn skip_whitespace(&mut self) -> Result<(), StoreError> {
        while matches!(self.peek_byte()?, Some(b' ' | b'\n' | b'\r' | b'\t')) {
            self.take_byte()?;
        }
        Ok(())
    }

    pub(super) fn expect(&mut self, expected: u8) -> Result<(), StoreError> {
        self.skip_whitespace()?;
        if self.take_byte()? == Some(expected) {
            Ok(())
        } else {
            Err(StoreError::MalformedRecord)
        }
    }

    pub(super) fn consume_if(&mut self, expected: u8) -> Result<bool, StoreError> {
        if self.peek_byte()? == Some(expected) {
            self.take_byte()?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub(super) fn read_string(&mut self, capture_limit: usize) -> Result<JsonString, StoreError> {
        self.expect(b'"')?;
        let raw_start = self.position;
        let mut captured = Vec::with_capacity(capture_limit.min(STRING_CAPTURE_BYTES));
        let mut capture_fits = true;
        let mut byte_length = 0_u64;
        let mut has_non_whitespace = false;
        loop {
            let character_start = self.position;
            let first = self.required_byte()?;
            if first == b'"' {
                let captured = if capture_fits {
                    Some(String::from_utf8(captured).map_err(|_| StoreError::MalformedRecord)?)
                } else {
                    None
                };
                return Ok(JsonString {
                    captured,
                    raw_start,
                    raw_end: character_start,
                    byte_length,
                    has_non_whitespace,
                });
            }
            let character = self.decode_string_character(first)?;
            let character_length =
                u64::try_from(character.len_utf8()).map_err(|_| StoreError::LimitExceeded)?;
            byte_length = byte_length
                .checked_add(character_length)
                .ok_or(StoreError::LimitExceeded)?;
            has_non_whitespace |= !character.is_whitespace();
            let capture_length = captured
                .len()
                .checked_add(character.len_utf8())
                .ok_or(StoreError::LimitExceeded)?;
            if capture_fits && capture_length <= capture_limit {
                let mut encoded = [0; 4];
                captured.extend_from_slice(character.encode_utf8(&mut encoded).as_bytes());
            } else {
                capture_fits = false;
                captured.clear();
            }
        }
    }

    pub(super) fn read_text_chunk(
        &mut self,
        string_end: u64,
        max_bytes: usize,
    ) -> Result<String, StoreError> {
        if string_end < self.position || string_end > self.total || max_bytes == 0 {
            return Err(StoreError::InvalidTranscriptCursor);
        }
        let mut text = String::with_capacity(max_bytes);
        while self.position < string_end && text.len() < max_bytes {
            let character_start = self.position;
            let first = self.required_byte()?;
            if first == b'"' {
                return Err(StoreError::MalformedRecord);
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

    fn decode_string_character(&mut self, first: u8) -> Result<char, StoreError> {
        match first {
            b'\\' => self.decode_escape(),
            0..=0x1f | b'"' => Err(StoreError::MalformedRecord),
            0..=0x7f => Ok(char::from(first)),
            0xc2..=0xdf => self.decode_two_byte_character(first),
            0xe0..=0xef => self.decode_three_byte_character(first),
            0xf0..=0xf4 => self.decode_four_byte_character(first),
            _ => Err(StoreError::MalformedRecord),
        }
    }

    fn decode_two_byte_character(&mut self, first: u8) -> Result<char, StoreError> {
        let second = self.continuation_byte(0x80, 0xbf)?;
        let codepoint = (u32::from(first & 0x1f) << 6) | u32::from(second & 0x3f);
        char::from_u32(codepoint).ok_or(StoreError::MalformedRecord)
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
        char::from_u32(codepoint).ok_or(StoreError::MalformedRecord)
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
        char::from_u32(codepoint).ok_or(StoreError::MalformedRecord)
    }

    fn continuation_byte(&mut self, minimum: u8, maximum: u8) -> Result<u8, StoreError> {
        let byte = self.required_byte()?;
        if (minimum..=maximum).contains(&byte) {
            Ok(byte)
        } else {
            Err(StoreError::MalformedRecord)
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
            _ => Err(StoreError::MalformedRecord),
        }
    }

    fn decode_unicode_escape(&mut self) -> Result<char, StoreError> {
        let first = u32::from(self.read_hex_quad()?);
        let codepoint = match first {
            0xd800..=0xdbff => {
                if self.required_byte()? != b'\\' || self.required_byte()? != b'u' {
                    return Err(StoreError::MalformedRecord);
                }
                let second = u32::from(self.read_hex_quad()?);
                if !(0xdc00..=0xdfff).contains(&second) {
                    return Err(StoreError::MalformedRecord);
                }
                0x10000 + ((first - 0xd800) << 10) + (second - 0xdc00)
            }
            0xdc00..=0xdfff => return Err(StoreError::MalformedRecord),
            _ => first,
        };
        char::from_u32(codepoint).ok_or(StoreError::MalformedRecord)
    }

    fn read_hex_quad(&mut self) -> Result<u16, StoreError> {
        let mut value = 0_u16;
        for _ in 0..4 {
            let byte = self.required_byte()?;
            let digit = match byte {
                b'0'..=b'9' => u16::from(byte - b'0'),
                b'a'..=b'f' => 10 + u16::from(byte - b'a'),
                b'A'..=b'F' => 10 + u16::from(byte - b'A'),
                _ => return Err(StoreError::MalformedRecord),
            };
            value = value
                .checked_mul(16)
                .and_then(|value| value.checked_add(digit))
                .ok_or(StoreError::MalformedRecord)?;
        }
        Ok(value)
    }

    pub(super) fn skip_value(&mut self, depth: usize) -> Result<(), StoreError> {
        if depth > JSON_DEPTH_LIMIT {
            return Err(StoreError::MalformedRecord);
        }
        self.skip_whitespace()?;
        match self.peek_byte()? {
            Some(b'"') => self.read_string(0).map(|_| ()),
            Some(b'{') => self.skip_object(depth + 1),
            Some(b'[') => self.skip_array(depth + 1),
            Some(b't') => self.skip_literal(b"true"),
            Some(b'f') => self.skip_literal(b"false"),
            Some(b'n') => self.skip_literal(b"null"),
            Some(b'-' | b'0'..=b'9') => self.skip_number(),
            _ => Err(StoreError::MalformedRecord),
        }
    }

    fn skip_object(&mut self, depth: usize) -> Result<(), StoreError> {
        if depth > JSON_DEPTH_LIMIT {
            return Err(StoreError::MalformedRecord);
        }
        self.expect(b'{')?;
        self.skip_whitespace()?;
        if self.consume_if(b'}')? {
            return Ok(());
        }
        loop {
            self.read_string(STRING_CAPTURE_BYTES)?;
            self.expect(b':')?;
            self.skip_value(depth)?;
            self.skip_whitespace()?;
            if self.consume_if(b'}')? {
                return Ok(());
            }
            if !self.consume_if(b',')? {
                return Err(StoreError::MalformedRecord);
            }
        }
    }

    fn skip_array(&mut self, depth: usize) -> Result<(), StoreError> {
        if depth > JSON_DEPTH_LIMIT {
            return Err(StoreError::MalformedRecord);
        }
        self.expect(b'[')?;
        self.skip_whitespace()?;
        if self.consume_if(b']')? {
            return Ok(());
        }
        loop {
            self.skip_value(depth)?;
            self.skip_whitespace()?;
            if self.consume_if(b']')? {
                return Ok(());
            }
            if !self.consume_if(b',')? {
                return Err(StoreError::MalformedRecord);
            }
        }
    }

    fn skip_literal(&mut self, literal: &[u8]) -> Result<(), StoreError> {
        for expected in literal {
            if self.take_byte()? != Some(*expected) {
                return Err(StoreError::MalformedRecord);
            }
        }
        Ok(())
    }

    fn skip_number(&mut self) -> Result<(), StoreError> {
        self.consume_if(b'-')?;
        match self.take_byte()? {
            Some(b'0') => {
                if matches!(self.peek_byte()?, Some(b'0'..=b'9')) {
                    return Err(StoreError::MalformedRecord);
                }
            }
            Some(b'1'..=b'9') => self.consume_digits()?,
            _ => return Err(StoreError::MalformedRecord),
        }
        if self.consume_if(b'.')? {
            self.require_digit()?;
            self.consume_digits()?;
        }
        if matches!(self.peek_byte()?, Some(b'e' | b'E')) {
            self.take_byte()?;
            if matches!(self.peek_byte()?, Some(b'+' | b'-')) {
                self.take_byte()?;
            }
            self.require_digit()?;
            self.consume_digits()?;
        }
        Ok(())
    }

    fn require_digit(&mut self) -> Result<(), StoreError> {
        if matches!(self.take_byte()?, Some(b'0'..=b'9')) {
            Ok(())
        } else {
            Err(StoreError::MalformedRecord)
        }
    }

    fn consume_digits(&mut self) -> Result<(), StoreError> {
        while matches!(self.peek_byte()?, Some(b'0'..=b'9')) {
            self.take_byte()?;
        }
        Ok(())
    }

    pub(super) fn finish(&mut self) -> Result<(), StoreError> {
        self.skip_whitespace()?;
        if self.peek_byte()?.is_none() {
            Ok(())
        } else {
            Err(StoreError::MalformedRecord)
        }
    }
}
