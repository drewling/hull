use super::presentation::{
    MAX_FETCH_PREVIEW_CHARS, MAX_HOOK_TOOL_RESULT_CHARS, MAX_TOOL_CARD_PATH_CHARS,
    MAX_TOOL_CARD_PREVIEW_CHARS, TranscriptSegment, compaction_divider_text,
    decode_provider_tool_name, inbox_question_result_for_message, message_text,
    research_result_for_message, research_result_from_json, sender_display_label,
    tool_file_card_details, tool_name_display, tool_result_details_text, tool_result_preview,
    transcript_display_message, transcript_segments, transcript_truncation_notice,
};
use super::{
    CompactionDivider, ProvisionalOutputEvent, TranscriptHistoryLoadState, TranscriptMessageKey,
    TranscriptPageLoadState, TranscriptRow, TranscriptRowKind, TranscriptView,
    append_provisional_output, apply_activity_attempt_change, compaction_divider,
    is_duplicate_compaction_divider, merge_run_descriptor, run_metadata_with_authored_message,
    transcript_message_for_display, transcript_message_without_paired_results,
    transcript_tool_pairs,
};
use hull_core::{
    AttemptId, ContentBlock, Message, MessageId, Role, RunId, TaskId, ToolCall, ToolCallId,
    ToolOutcome, ToolResult,
};
use hull_runtime::{SeatTranscriptRun, TranscriptMessageBlock};

type DescriptorGate = (
    tokio::sync::oneshot::Sender<()>,
    tokio::sync::oneshot::Receiver<()>,
);
type DescriptorTarget = (Option<hull_core::ProjectId>, hull_core::SeatId);
static DESCRIPTOR_GATES: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<DescriptorTarget, DescriptorGate>>,
> = std::sync::OnceLock::new();

pub(crate) fn hold_descriptor_read(
    target: DescriptorTarget,
) -> (
    tokio::sync::oneshot::Receiver<()>,
    tokio::sync::oneshot::Sender<()>,
) {
    let (started, observed) = tokio::sync::oneshot::channel();
    let (release, waiting) = tokio::sync::oneshot::channel();
    DESCRIPTOR_GATES
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .insert(target, (started, waiting));
    (observed, release)
}

pub(crate) async fn wait_descriptor_read(target: DescriptorTarget) {
    let gate = DESCRIPTOR_GATES
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .remove(&target);
    if let Some((started, waiting)) = gate {
        let _test_result = started.send(());
        let _test_result = waiting.await;
    }
}

pub(crate) fn diagnostic(view: &TranscriptView, expected: Option<&str>) -> String {
    if let Some(expected) = expected {
        let durable = view.rows.iter().any(|row| {
            matches!(&row.kind, TranscriptRowKind::Block(block)
                if transcript_display_message(&block.message).is_some_and(|(_, text)| text == expected))
        });
        let matched_page_loaded = view.rows.iter().any(|row| {
            matches!(&row.kind, TranscriptRowKind::Block(block)
                if transcript_display_message(&block.message).is_some_and(|(_, text)| text == expected))
                && view.loaded_runs.iter().any(|run| run.metadata.run == row.run && run.page_load_state == TranscriptPageLoadState::Loaded)
        });
        return format!(
            "run_present={}; history={:?}; page_loaded={}; page_loading={}; pending_refresh={}; reload_pending={}; load_active={}; stream_active={}; error_present={}; provisional_match={}; durable_match={}; matched_page_loaded={}; settled={}",
            view.run.is_some(),
            view.history_load_state,
            view.loaded_runs
                .iter()
                .any(|run| run.page_load_state == TranscriptPageLoadState::Loaded),
            view.loaded_runs.iter().any(|run| matches!(
                run.page_load_state,
                TranscriptPageLoadState::LoadingFirstPage
                    | TranscriptPageLoadState::LoadingNextPage
            )),
            view.pending_run_refresh.is_some(),
            view.history_reload_pending,
            view.load_task.is_some(),
            view.stream_task.is_some(),
            view.error.is_some(),
            view.provisional_text == expected,
            durable,
            matched_page_loaded,
            settled_copy_target(view, expected).is_some(),
        );
    }
    format!(
        "run_present={}; descriptor_count={}; loaded_pages={:?}; history={:?}; pending_refresh={}; reload={}; copy_feedback={}; row_roles={:?}",
        view.run.is_some(),
        view.run_descriptors.len(),
        view.loaded_runs
            .iter()
            .map(|item| item.page_load_state)
            .collect::<Vec<_>>(),
        view.history_load_state,
        view.pending_run_refresh.is_some(),
        view.history_reload_pending,
        view.copied_target.is_some(),
        view.rows
            .iter()
            .map(|row| row.message().role())
            .collect::<Vec<_>>()
    )
}

pub(crate) fn settled_copy_target(view: &TranscriptView, expected: &str) -> Option<String> {
    if view.history_load_state != TranscriptHistoryLoadState::Loaded
        || view.pending_run_refresh.is_some()
        || view.history_reload_pending
    {
        return None;
    }
    view.rows.iter().find_map(|row| {
        let TranscriptRowKind::Block(block) = &row.kind else {
            return None;
        };
        (view.loaded_runs.iter().any(|run| {
            run.metadata.run == row.run && run.page_load_state == TranscriptPageLoadState::Loaded
        }) && transcript_display_message(&block.message).is_some_and(|(_, text)| text == expected))
        .then(|| {
            let key = TranscriptMessageKey::Block {
                run: row.run,
                sequence: block.sequence,
            };
            format!("transcript-message-copy-{}", key.suffix())
        })
    })
}

pub(crate) fn has_load_error(view: &TranscriptView) -> bool {
    view.error.is_some()
}

pub(crate) fn has_user_prompt_display_text(view: &TranscriptView, expected: &str) -> bool {
    view.rows.iter().any(|row| {
        row.message().role() == Role::User && row.message().display_text() == Some(expected)
    })
}

fn transcript_block(sequence: u64, text: &str) -> TranscriptMessageBlock {
    TranscriptMessageBlock {
        sequence,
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
mod history;
mod hook_history;
mod message_rendering;
mod projection;
mod research_results;
mod streaming;
mod tool_cards;
mod tool_results;
