use super::presentation::{
    MAX_FETCH_PREVIEW_CHARS, MAX_HOOK_TOOL_RESULT_CHARS, MAX_TOOL_CARD_PATH_CHARS,
    MAX_TOOL_CARD_PREVIEW_CHARS, TranscriptSegment, compaction_divider_text,
    compaction_summary_display_text, decode_provider_tool_name, hook_tool_result_details_text,
    inbox_question_result_for_message, message_text, research_result_for_message,
    research_result_from_json, tool_call_card_name, tool_denial_message, tool_file_card_details,
    tool_name_display, tool_result_details_text, transcript_display_message, transcript_segments,
    transcript_truncation_notice,
};
use super::{
    ActiveRunWaitingState, CompactionDivider, ProvisionalOutputEvent, TranscriptRow,
    TranscriptRowKind, TranscriptView, append_provisional_output, apply_activity_attempt_change,
    compaction_divider, is_duplicate_compaction_divider, merge_run_descriptor,
    run_metadata_with_authored_message, should_show_active_run_waiting,
    transcript_blocks_without_repeated_hook_configuration_diagnostics, transcript_hook_call_ids,
    transcript_message_for_display, transcript_message_without_paired_results,
    transcript_tool_pairs,
};
use hull_core::{
    AttemptId, ContentBlock, Message, MessageId, Role, RunId, TaskId, ToolCall, ToolCallId,
    ToolOutcome, ToolResult,
};
use hull_runtime::{SeatTranscriptRun, TranscriptMessageBlock};

pub(crate) fn has_load_error(view: &TranscriptView) -> bool {
    view.error.is_some()
}

fn transcript_block(sequence: u64, text: &str) -> TranscriptMessageBlock {
    TranscriptMessageBlock {
        sequence,
        artifact: hull_core::ArtifactRef {
            path: hull_core::ProjectRelativePath::new(format!("transcript/{sequence}.json"))
                .expect("valid transcript test path"),
            content_hash: hull_core::ContentHash::sha256(text.as_bytes()),
            media_type: Some("application/json".to_owned()),
        },
        message: Message::new(
            MessageId::new(),
            Role::System,
            vec![ContentBlock::Text {
                text: text.to_owned(),
            }],
        ),
        committed_at: None,
    }
}

mod compaction;
mod message_rendering;
mod projection;
mod research_results;
mod streaming;
mod tool_cards;
mod tool_results;
