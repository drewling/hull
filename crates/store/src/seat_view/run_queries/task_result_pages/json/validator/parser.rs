use super::*;

mod search;
mod tokens;

impl TaskMessageValidation {
    pub(crate) fn new(expected_message: MessageId) -> Self {
        Self {
            version: STATE_VERSION,
            expected_message,
            offset: 0,
            frames: Vec::new(),
            pending: None,
            metadata: None,
            searching_content: false,
            found_text: None,
            content_complete: false,
            search_text_length: None,
            search_text_offset: None,
        }
    }

    pub(super) fn advance(
        &mut self,
        reader: &mut JsonReader<'_>,
        byte_budget: usize,
    ) -> Result<Option<TaskMessageValidationResult>, StoreError> {
        if self.version != STATE_VERSION || self.frames.len() > JSON_DEPTH_LIMIT + 4 {
            return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
        }
        let mut remaining = byte_budget;
        while remaining > 0 {
            if let Some(cursor) = self.found_text.take() {
                return Ok(Some(TaskMessageValidationResult::TextFound(cursor)));
            }
            if self.content_complete {
                return Ok(Some(TaskMessageValidationResult::End));
            }
            if self.pending.is_some() {
                if !self.advance_pending(reader, &mut remaining)? {
                    break;
                }
                continue;
            }
            if self.metadata.is_some() {
                if !self.skip_whitespace(reader, &mut remaining)? {
                    break;
                }
                if reader.peek_byte()?.is_none() {
                    return Ok(self.metadata.map(TaskMessageValidationResult::Complete));
                }
                return Err(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                ));
            }
            if self.frames.is_empty() {
                self.expect_byte(reader, &mut remaining, b'{')?;
                self.push_object(ObjectContext::Message)?;
                continue;
            }
            match self.frames.last() {
                Some(Frame::Object(frame)) => {
                    self.advance_object(reader, &mut remaining, frame.state)?
                }
                Some(Frame::Array(frame)) => {
                    self.advance_array(reader, &mut remaining, frame.state)?
                }
                None => {
                    return Err(StoreError::Persistence(
                        crate::PersistenceError::MalformedRecord,
                    ));
                }
            }
        }
        self.offset = reader.position();
        Ok(None)
    }

    fn advance_object(
        &mut self,
        reader: &mut JsonReader<'_>,
        remaining: &mut usize,
        state: ObjectState,
    ) -> Result<(), StoreError> {
        match state {
            ObjectState::KeyOrEnd | ObjectState::Key => {
                if !self.skip_whitespace(reader, remaining)? {
                    return Ok(());
                }
                match reader.peek_byte()? {
                    Some(b'}') if state == ObjectState::KeyOrEnd => {
                        self.take_expected(reader, remaining, b'}')?;
                        self.close_object(reader.position())?;
                    }
                    Some(b'"') => self.start_string(reader, remaining, StringTarget::Key)?,
                    _ => {
                        return Err(StoreError::Persistence(
                            crate::PersistenceError::MalformedRecord,
                        ));
                    }
                }
            }
            ObjectState::Colon => {
                if !self.skip_whitespace(reader, remaining)? {
                    return Ok(());
                }
                self.expect_byte(reader, remaining, b':')?;
                self.set_object_state(ObjectState::Value)?;
            }
            ObjectState::Value => {
                if !self.skip_whitespace(reader, remaining)? {
                    return Ok(());
                }
                self.start_value(reader, remaining)?;
            }
            ObjectState::Separator => {
                if !self.skip_whitespace(reader, remaining)? {
                    return Ok(());
                }
                match reader.peek_byte()? {
                    Some(b',') => {
                        self.take_expected(reader, remaining, b',')?;
                        self.set_object_state(ObjectState::Key)?;
                    }
                    Some(b'}') => {
                        self.take_expected(reader, remaining, b'}')?;
                        self.close_object(reader.position())?;
                    }
                    _ => {
                        return Err(StoreError::Persistence(
                            crate::PersistenceError::MalformedRecord,
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    fn advance_array(
        &mut self,
        reader: &mut JsonReader<'_>,
        remaining: &mut usize,
        state: ArrayState,
    ) -> Result<(), StoreError> {
        match state {
            ArrayState::ValueOrEnd | ArrayState::Value => {
                if !self.skip_whitespace(reader, remaining)? {
                    return Ok(());
                }
                if state == ArrayState::ValueOrEnd && reader.peek_byte()? == Some(b']') {
                    self.take_expected(reader, remaining, b']')?;
                    self.close_array()?;
                } else {
                    self.start_value(reader, remaining)?;
                }
            }
            ArrayState::Separator => {
                if !self.skip_whitespace(reader, remaining)? {
                    return Ok(());
                }
                match reader.peek_byte()? {
                    Some(b',') => {
                        self.take_expected(reader, remaining, b',')?;
                        self.set_array_state(ArrayState::Value)?;
                    }
                    Some(b']') => {
                        self.take_expected(reader, remaining, b']')?;
                        self.close_array()?;
                    }
                    _ => {
                        return Err(StoreError::Persistence(
                            crate::PersistenceError::MalformedRecord,
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    fn start_value(
        &mut self,
        reader: &mut JsonReader<'_>,
        remaining: &mut usize,
    ) -> Result<(), StoreError> {
        let context = self.value_context()?;
        let Some(first) = reader.peek_byte()? else {
            return Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ));
        };
        match context {
            ValueContext::MessageId if first == b'"' => {
                self.start_string(reader, remaining, StringTarget::MessageId)
            }
            ValueContext::MessageRole if first == b'"' => {
                self.start_string(reader, remaining, StringTarget::MessageRole)
            }
            ValueContext::ContentType if first == b'"' => {
                self.start_string(reader, remaining, StringTarget::ContentType)
            }
            ValueContext::MessageContent if first == b'[' => {
                self.take_expected(reader, remaining, b'[')?;
                self.push_array(ArrayContext::Content)
            }
            ValueContext::ContentItem if first == b'{' => {
                self.take_expected(reader, remaining, b'{')?;
                self.push_object(ObjectContext::ContentBlock)
            }
            ValueContext::ContentValue if first == b'{' => {
                self.take_expected(reader, remaining, b'{')?;
                self.push_object(ObjectContext::ContentValue)
            }
            ValueContext::ContentText => {
                self.increment_text_count()?;
                if first == b'"' {
                    self.set_text_string(true)?;
                    self.start_string(reader, remaining, StringTarget::ContentText)
                } else {
                    self.set_text_string(false)?;
                    self.start_generic_value(reader, remaining, first)
                }
            }
            ValueContext::Generic => self.start_generic_value(reader, remaining, first),
            _ => Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            )),
        }
    }

    fn start_generic_value(
        &mut self,
        reader: &mut JsonReader<'_>,
        remaining: &mut usize,
        first: u8,
    ) -> Result<(), StoreError> {
        match first {
            b'"' => self.start_string(reader, remaining, StringTarget::GenericValue),
            b'{' => {
                self.take_expected(reader, remaining, b'{')?;
                self.push_object(ObjectContext::Generic)
            }
            b'[' => {
                self.take_expected(reader, remaining, b'[')?;
                self.push_array(ArrayContext::Generic)
            }
            b't' => self.start_literal(reader, remaining, LiteralKind::True),
            b'f' => self.start_literal(reader, remaining, LiteralKind::False),
            b'n' => self.start_literal(reader, remaining, LiteralKind::Null),
            b'-' | b'0'..=b'9' => self.start_number(reader, remaining, first),
            _ => Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            )),
        }
    }

    fn value_context(&self) -> Result<ValueContext, StoreError> {
        match self.frames.last() {
            Some(Frame::Object(frame)) => match frame.context {
                ObjectContext::Message => match frame.key.as_deref() {
                    Some("id") => Ok(ValueContext::MessageId),
                    Some("role") => Ok(ValueContext::MessageRole),
                    Some("content") => Ok(ValueContext::MessageContent),
                    _ => Ok(ValueContext::Generic),
                },
                ObjectContext::ContentBlock => match frame.key.as_deref() {
                    Some("type") => Ok(ValueContext::ContentType),
                    Some("value") => Ok(ValueContext::ContentValue),
                    _ => Ok(ValueContext::Generic),
                },
                ObjectContext::ContentValue => match frame.key.as_deref() {
                    Some("text") => Ok(ValueContext::ContentText),
                    _ => Ok(ValueContext::Generic),
                },
                ObjectContext::Generic => Ok(ValueContext::Generic),
            },
            Some(Frame::Array(ArrayFrame {
                context: ArrayContext::Content,
                ..
            })) => Ok(ValueContext::ContentItem),
            Some(Frame::Array(ArrayFrame {
                context: ArrayContext::Generic,
                ..
            })) => Ok(ValueContext::Generic),
            None => Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            )),
        }
    }

    fn complete_key(&mut self, key: Option<String>) -> Result<(), StoreError> {
        let Some(Frame::Object(frame)) = self.frames.last_mut() else {
            return Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ));
        };
        if !matches!(frame.state, ObjectState::KeyOrEnd | ObjectState::Key) {
            return Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ));
        }
        match frame.context {
            ObjectContext::Message => match key.as_deref() {
                Some("id") => mark_seen(&mut frame.seen, ROOT_ID)?,
                Some("role") => mark_seen(&mut frame.seen, ROOT_ROLE)?,
                Some("content") => mark_seen(&mut frame.seen, ROOT_CONTENT)?,
                Some("sender_label") => mark_seen(&mut frame.seen, ROOT_SENDER)?,
                Some("display_text") => mark_seen(&mut frame.seen, ROOT_DISPLAY)?,
                Some("covered_up_to") => mark_seen(&mut frame.seen, ROOT_COVERED)?,
                _ => {}
            },
            ObjectContext::ContentBlock => match key.as_deref() {
                Some("type") => mark_seen(&mut frame.seen, BLOCK_TYPE)?,
                Some("value") => mark_seen(&mut frame.seen, BLOCK_VALUE)?,
                _ => {}
            },
            ObjectContext::ContentValue | ObjectContext::Generic => {}
        }
        frame.key = key;
        frame.state = ObjectState::Colon;
        Ok(())
    }

    fn complete_generic_value(&mut self) -> Result<(), StoreError> {
        match self.frames.last_mut() {
            Some(Frame::Object(frame)) if frame.state == ObjectState::Value => {
                frame.state = ObjectState::Separator;
            }
            Some(Frame::Array(frame))
                if matches!(frame.state, ArrayState::ValueOrEnd | ArrayState::Value) =>
            {
                frame.state = ArrayState::Separator;
            }
            _ => {
                return Err(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                ));
            }
        }
        Ok(())
    }

    fn current_object_mut(
        &mut self,
        context: ObjectContext,
    ) -> Result<&mut ObjectFrame, StoreError> {
        let Some(Frame::Object(frame)) = self.frames.last_mut() else {
            return Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ));
        };
        if frame.context != context || frame.state != ObjectState::Value {
            return Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ));
        }
        Ok(frame)
    }

    fn increment_text_count(&mut self) -> Result<(), StoreError> {
        let Some(Frame::Object(frame)) = self.frames.last_mut() else {
            return Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ));
        };
        if frame.context != ObjectContext::ContentValue || frame.state != ObjectState::Value {
            return Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ));
        }
        frame.text_count = frame
            .text_count
            .checked_add(1)
            .ok_or(StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
        Ok(())
    }

    fn set_text_string(&mut self, value: bool) -> Result<(), StoreError> {
        let Some(Frame::Object(frame)) = self.frames.last_mut() else {
            return Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ));
        };
        if frame.context != ObjectContext::ContentValue || frame.state != ObjectState::Value {
            return Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ));
        }
        frame.text_is_string = value;
        Ok(())
    }

    fn close_object(&mut self, after_object: u64) -> Result<(), StoreError> {
        let Some(Frame::Object(frame)) = self.frames.pop() else {
            return Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ));
        };
        if frame.context == ObjectContext::Message {
            if frame.message != Some(self.expected_message) {
                return Err(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                ));
            }
            let content = frame.content.ok_or(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ))?;
            self.metadata = Some(TaskMessageMetadata {
                role: frame.role.ok_or(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                ))?,
                text_length: content.text_length,
                has_non_whitespace: content.has_non_whitespace,
                first_text: content.first_text,
            });
            return Ok(());
        }
        let closed = match frame.context {
            ObjectContext::Message => {
                return Err(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                ));
            }
            ObjectContext::ContentBlock => {
                let kind = frame.kind.ok_or(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                ))?;
                let value = frame.value.ok_or(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                ))?;
                if !matches!(
                    kind.as_str(),
                    "text" | "image" | "file" | "tool_call" | "tool_result"
                ) {
                    return Err(StoreError::Persistence(
                        crate::PersistenceError::MalformedRecord,
                    ));
                }
                if kind == "text"
                    && (value.text_count != 1 || !value.text_is_string || value.text.is_none())
                {
                    return Err(StoreError::Persistence(
                        crate::PersistenceError::MalformedRecord,
                    ));
                }
                ClosedFrame::ContentBlock { kind, value }
            }
            ObjectContext::ContentValue => ClosedFrame::ContentValue(ValueSummary {
                text_count: frame.text_count,
                text_is_string: frame.text_is_string,
                text: frame.text,
            }),
            ObjectContext::Generic => ClosedFrame::Generic,
        };
        self.complete_child(closed, after_object)
    }

    fn close_array(&mut self) -> Result<(), StoreError> {
        let Some(Frame::Array(frame)) = self.frames.pop() else {
            return Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ));
        };
        if self.searching_content
            && frame.context == ArrayContext::Content
            && self.frames.is_empty()
        {
            self.content_complete = true;
            return Ok(());
        }
        match frame.context {
            ArrayContext::Content => self.complete_child(
                ClosedFrame::ContentArray(ContentSummary {
                    text_length: frame.text_length,
                    has_non_whitespace: frame.has_non_whitespace,
                    first_text: frame.first_text,
                }),
                0,
            ),
            ArrayContext::Generic => self.complete_child(ClosedFrame::Generic, 0),
        }
    }

    fn complete_child(&mut self, child: ClosedFrame, after_block: u64) -> Result<(), StoreError> {
        let searching_content = self.searching_content;
        let mut found_text = None;
        let result = match (self.frames.last_mut(), child) {
            (Some(Frame::Object(parent)), ClosedFrame::ContentArray(content))
                if parent.context == ObjectContext::Message
                    && parent.state == ObjectState::Value =>
            {
                parent.content = Some(content);
                parent.state = ObjectState::Separator;
                Ok(())
            }
            (Some(Frame::Array(parent)), ClosedFrame::ContentBlock { kind, value })
                if parent.context == ArrayContext::Content
                    && matches!(parent.state, ArrayState::ValueOrEnd | ArrayState::Value) =>
            {
                if kind == "text" {
                    let text = value.text.ok_or(StoreError::Persistence(
                        crate::PersistenceError::MalformedRecord,
                    ))?;
                    if searching_content {
                        if text.byte_length > 0 {
                            found_text = Some(TaskTextStreamCursor {
                                raw_offset: text.raw_start,
                                string_end: text.raw_end,
                                after_block_offset: after_block,
                                in_text_string: true,
                            });
                        }
                    } else {
                        parent.text_length = parent
                            .text_length
                            .checked_add(text.byte_length)
                            .ok_or(StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
                        parent.has_non_whitespace |= text.has_non_whitespace;
                        if parent.first_text.is_none() && text.byte_length > 0 {
                            parent.first_text = Some(TaskTextStreamCursor {
                                raw_offset: text.raw_start,
                                string_end: text.raw_end,
                                after_block_offset: after_block,
                                in_text_string: true,
                            });
                        }
                    }
                }
                parent.state = ArrayState::Separator;
                Ok(())
            }
            (Some(Frame::Object(parent)), ClosedFrame::ContentValue(value))
                if parent.context == ObjectContext::ContentBlock
                    && parent.state == ObjectState::Value =>
            {
                parent.value = Some(value);
                parent.state = ObjectState::Separator;
                Ok(())
            }
            (Some(Frame::Object(parent)), ClosedFrame::Generic)
                if parent.state == ObjectState::Value =>
            {
                parent.state = ObjectState::Separator;
                Ok(())
            }
            (Some(Frame::Array(parent)), ClosedFrame::Generic)
                if matches!(parent.state, ArrayState::ValueOrEnd | ArrayState::Value) =>
            {
                parent.state = ArrayState::Separator;
                Ok(())
            }
            _ => Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            )),
        };
        if let Some(cursor) = found_text {
            self.found_text = Some(cursor);
        }
        result
    }

    fn push_object(&mut self, context: ObjectContext) -> Result<(), StoreError> {
        self.push_frame(Frame::Object(ObjectFrame {
            context,
            state: ObjectState::KeyOrEnd,
            key: None,
            seen: 0,
            message: None,
            role: None,
            content: None,
            kind: None,
            value: None,
            text_count: 0,
            text_is_string: false,
            text: None,
        }))
    }

    fn push_array(&mut self, context: ArrayContext) -> Result<(), StoreError> {
        self.push_frame(Frame::Array(ArrayFrame {
            context,
            state: ArrayState::ValueOrEnd,
            text_length: 0,
            has_non_whitespace: false,
            first_text: None,
        }))
    }

    fn push_frame(&mut self, frame: Frame) -> Result<(), StoreError> {
        if self.frames.len() >= JSON_DEPTH_LIMIT + 4 {
            return Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ));
        }
        self.frames.push(frame);
        Ok(())
    }

    fn set_object_state(&mut self, state: ObjectState) -> Result<(), StoreError> {
        let Some(Frame::Object(frame)) = self.frames.last_mut() else {
            return Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ));
        };
        frame.state = state;
        Ok(())
    }

    fn set_array_state(&mut self, state: ArrayState) -> Result<(), StoreError> {
        let Some(Frame::Array(frame)) = self.frames.last_mut() else {
            return Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ));
        };
        frame.state = state;
        Ok(())
    }

    fn expect_byte(
        &self,
        reader: &mut JsonReader<'_>,
        remaining: &mut usize,
        expected: u8,
    ) -> Result<(), StoreError> {
        self.take_expected(reader, remaining, expected)
    }

    fn take_expected(
        &self,
        reader: &mut JsonReader<'_>,
        remaining: &mut usize,
        expected: u8,
    ) -> Result<(), StoreError> {
        if *remaining == 0 {
            return Ok(());
        }
        if reader.take_byte()? == Some(expected) {
            *remaining -= 1;
            Ok(())
        } else {
            Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ))
        }
    }

    fn skip_whitespace(
        &self,
        reader: &mut JsonReader<'_>,
        remaining: &mut usize,
    ) -> Result<bool, StoreError> {
        while *remaining > 0 {
            if !matches!(reader.peek_byte()?, Some(b' ' | b'\n' | b'\r' | b'\t')) {
                return Ok(true);
            }
            reader.take_byte()?;
            *remaining -= 1;
        }
        Ok(false)
    }
}

fn mark_seen(seen: &mut u8, bit: u8) -> Result<(), StoreError> {
    if *seen & bit != 0 {
        return Err(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ));
    }
    *seen |= bit;
    Ok(())
}
