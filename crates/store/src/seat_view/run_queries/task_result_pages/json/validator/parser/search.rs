use super::*;

impl TaskMessageValidation {
    pub(crate) fn new_content_search(
        expected_message: MessageId,
        offset: u64,
        text_length: u64,
        text_offset: u64,
    ) -> Self {
        let mut state = Self::new(expected_message);
        state.offset = offset;
        state.searching_content = true;
        state.search_text_length = Some(text_length);
        state.search_text_offset = Some(text_offset);
        state.frames.push(Frame::Array(ArrayFrame {
            context: ArrayContext::Content,
            state: ArrayState::Separator,
            text_length: 0,
            has_non_whitespace: false,
            first_text: None,
        }));
        state
    }
}
