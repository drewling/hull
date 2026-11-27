use super::super::*;

impl TaskMessageValidation {
    pub(super) fn start_string(
        &mut self,
        reader: &mut JsonReader<'_>,
        remaining: &mut usize,
        target: StringTarget,
    ) -> Result<(), StoreError> {
        self.take_expected(reader, remaining, b'"')?;
        let capture_limit = match target {
            StringTarget::Key
            | StringTarget::MessageId
            | StringTarget::MessageRole
            | StringTarget::ContentType => STRING_CAPTURE_BYTES,
            StringTarget::ContentText | StringTarget::GenericValue => 0,
        };
        self.pending = Some(PendingToken::String(StringProgress {
            target,
            raw_start: reader.position(),
            byte_length: 0,
            has_non_whitespace: false,
            captured: Some(String::new()),
            capture_limit: u8::try_from(capture_limit)
                .map_err(|_| StoreError::Read(crate::ReadErrorKind::LimitExceeded))?,
        }));
        Ok(())
    }

    pub(super) fn start_literal(
        &mut self,
        reader: &mut JsonReader<'_>,
        remaining: &mut usize,
        kind: LiteralKind,
    ) -> Result<(), StoreError> {
        let expected = literal_bytes(kind);
        self.take_expected(reader, remaining, expected[0])?;
        self.pending = Some(PendingToken::Literal { kind, index: 1 });
        Ok(())
    }

    pub(super) fn start_number(
        &mut self,
        reader: &mut JsonReader<'_>,
        remaining: &mut usize,
        first: u8,
    ) -> Result<(), StoreError> {
        self.take_expected(reader, remaining, first)?;
        let state = match first {
            b'-' => NumberState::Minus,
            b'0' => NumberState::Zero,
            b'1'..=b'9' => NumberState::Integer,
            _ => {
                return Err(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                ));
            }
        };
        self.pending = Some(PendingToken::Number { state });
        Ok(())
    }

    pub(super) fn advance_pending(
        &mut self,
        reader: &mut JsonReader<'_>,
        remaining: &mut usize,
    ) -> Result<bool, StoreError> {
        match self.pending.take().ok_or(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ))? {
            PendingToken::String(progress) => self.advance_string(reader, remaining, progress),
            PendingToken::Literal { kind, index } => {
                self.advance_literal(reader, remaining, kind, index)
            }
            PendingToken::Number { state } => self.advance_number(reader, remaining, state),
        }
    }

    fn advance_string(
        &mut self,
        reader: &mut JsonReader<'_>,
        remaining: &mut usize,
        mut progress: StringProgress,
    ) -> Result<bool, StoreError> {
        if *remaining == 0 {
            self.pending = Some(PendingToken::String(progress));
            return Ok(false);
        }
        let character_start = reader.position();
        let first = reader.take_byte()?.ok_or(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ))?;
        *remaining = remaining.saturating_sub(1);
        if first == b'"' {
            let result = StringResult {
                captured: progress.captured,
                summary: TextSummary {
                    raw_start: progress.raw_start,
                    raw_end: character_start,
                    byte_length: progress.byte_length,
                    has_non_whitespace: progress.has_non_whitespace,
                },
            };
            self.complete_string(progress.target, result)?;
            return Ok(true);
        }
        let character = reader.decode_string_character(first)?;
        let consumed = usize::try_from(reader.position().saturating_sub(character_start))
            .map_err(|_| StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
        *remaining = remaining.saturating_sub(consumed.saturating_sub(1));
        let character_length = u64::try_from(character.len_utf8())
            .map_err(|_| StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
        progress.byte_length = progress
            .byte_length
            .checked_add(character_length)
            .ok_or(StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
        progress.has_non_whitespace |= !character.is_whitespace();
        let captured_length = progress
            .captured
            .as_ref()
            .map_or(usize::MAX, |captured| captured.len());
        if captured_length
            .checked_add(character.len_utf8())
            .is_some_and(|length| length <= usize::from(progress.capture_limit))
        {
            if let Some(captured) = &mut progress.captured {
                captured.push(character);
            }
        } else {
            progress.captured = None;
        }
        self.pending = Some(PendingToken::String(progress));
        Ok(true)
    }

    fn advance_literal(
        &mut self,
        reader: &mut JsonReader<'_>,
        remaining: &mut usize,
        kind: LiteralKind,
        mut index: u8,
    ) -> Result<bool, StoreError> {
        let expected = literal_bytes(kind);
        while usize::from(index) < expected.len() && *remaining > 0 {
            let byte = reader.take_byte()?.ok_or(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ))?;
            *remaining -= 1;
            if Some(byte) != expected.get(usize::from(index)).copied() {
                return Err(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                ));
            }
            index = index
                .checked_add(1)
                .ok_or(StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
        }
        if usize::from(index) == expected.len() {
            self.complete_generic_value()?;
            Ok(true)
        } else {
            self.pending = Some(PendingToken::Literal { kind, index });
            Ok(false)
        }
    }

    fn advance_number(
        &mut self,
        reader: &mut JsonReader<'_>,
        remaining: &mut usize,
        mut state: NumberState,
    ) -> Result<bool, StoreError> {
        if *remaining == 0 {
            self.pending = Some(PendingToken::Number { state });
            return Ok(false);
        }
        let Some(next) = reader.peek_byte()? else {
            if number_state_is_complete(state) {
                self.complete_generic_value()?;
                return Ok(true);
            }
            return Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ));
        };
        if let Some(next_state) = number_transition(state, next)? {
            reader.take_byte()?.ok_or(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ))?;
            *remaining -= 1;
            state = next_state;
            self.pending = Some(PendingToken::Number { state });
            Ok(true)
        } else if number_state_is_complete(state) && is_json_delimiter(next) {
            self.complete_generic_value()?;
            Ok(true)
        } else {
            Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ))
        }
    }

    fn complete_string(
        &mut self,
        target: StringTarget,
        result: StringResult,
    ) -> Result<(), StoreError> {
        match target {
            StringTarget::Key => self.complete_key(result.captured),
            StringTarget::MessageId | StringTarget::MessageRole | StringTarget::ContentType => {
                self.complete_message_field_string(target, result.captured)
            }
            StringTarget::ContentText => self.complete_content_text(result.summary),
            StringTarget::GenericValue => self.complete_generic_value(),
        }
    }

    fn complete_message_field_string(
        &mut self,
        target: StringTarget,
        captured: Option<String>,
    ) -> Result<(), StoreError> {
        let captured = captured.ok_or(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ))?;
        match target {
            StringTarget::MessageId => {
                self.current_object_mut(ObjectContext::Message)?.message =
                    Some(parse_id::<MessageId>(&captured)?);
            }
            StringTarget::MessageRole => {
                self.current_object_mut(ObjectContext::Message)?.role =
                    Some(parse_role(&captured)?);
            }
            StringTarget::ContentType => {
                self.current_object_mut(ObjectContext::ContentBlock)?.kind = Some(captured);
            }
            _ => {
                return Err(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                ));
            }
        }
        let context = if target == StringTarget::ContentType {
            ObjectContext::ContentBlock
        } else {
            ObjectContext::Message
        };
        self.current_object_mut(context)?.state = ObjectState::Separator;
        Ok(())
    }

    fn complete_content_text(&mut self, summary: TextSummary) -> Result<(), StoreError> {
        let frame = self.current_object_mut(ObjectContext::ContentValue)?;
        frame.text = Some(summary);
        frame.state = ObjectState::Separator;
        Ok(())
    }
}

fn literal_bytes(kind: LiteralKind) -> &'static [u8] {
    match kind {
        LiteralKind::True => b"true",
        LiteralKind::False => b"false",
        LiteralKind::Null => b"null",
    }
}

fn number_state_is_complete(state: NumberState) -> bool {
    matches!(
        state,
        NumberState::Zero
            | NumberState::Integer
            | NumberState::Fraction
            | NumberState::ExponentDigits
    )
}

fn number_transition(state: NumberState, byte: u8) -> Result<Option<NumberState>, StoreError> {
    let next = match (state, byte) {
        (NumberState::Minus, b'0') => NumberState::Zero,
        (NumberState::Minus, b'1'..=b'9') => NumberState::Integer,
        (NumberState::Zero, b'0'..=b'9') => {
            return Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ));
        }
        (NumberState::Integer, b'0'..=b'9') => NumberState::Integer,
        (NumberState::Zero | NumberState::Integer, b'.') => NumberState::DecimalPoint,
        (NumberState::Zero | NumberState::Integer | NumberState::Fraction, b'e' | b'E') => {
            NumberState::Exponent
        }
        (NumberState::DecimalPoint, b'0'..=b'9') => NumberState::Fraction,
        (NumberState::Fraction, b'0'..=b'9') => NumberState::Fraction,
        (NumberState::Exponent, b'+' | b'-') => NumberState::ExponentSign,
        (NumberState::Exponent | NumberState::ExponentSign, b'0'..=b'9') => {
            NumberState::ExponentDigits
        }
        (NumberState::ExponentDigits, b'0'..=b'9') => NumberState::ExponentDigits,
        _ => return Ok(None),
    };
    Ok(Some(next))
}

fn is_json_delimiter(byte: u8) -> bool {
    matches!(byte, b' ' | b'\n' | b'\r' | b'\t' | b',' | b']' | b'}')
}
