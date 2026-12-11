use super::presentation::{
    MAX_FETCH_PREVIEW_CHARS, MAX_HOOK_TOOL_RESULT_CHARS, TranscriptSegment,
    decode_provider_tool_name, inbox_question_result_for_message, message_text,
    research_result_for_message, research_result_from_json, sender_display_label,
    shell_result_text, tool_file_card_details, tool_name_display, tool_result_details_text,
    transcript_display_message, transcript_segments,
};
use super::{
    ProvisionalOutputEvent, TranscriptHistoryLoadState, TranscriptMessageKey,
    TranscriptPageLoadState, TranscriptRow, TranscriptRowKind, TranscriptView,
    append_provisional_output, apply_activity_attempt_change, merge_run_descriptor,
    transcript_message_for_display, transcript_message_without_paired_results,
    transcript_tool_pairs,
};
use crate::{runtime_data::RuntimeHostData, seat_view::SeatViewTarget};
use hull_core::TranscriptMessageBlock;
use hull_core::{
    AttemptId, ContentBlock, Message, MessageId, Role, RunId, TaskId, ToolCall, ToolCallId,
    ToolOutcome, ToolResult,
};
use hull_runtime::SeatTranscriptRun;

type DescriptorGate = (
    tokio::sync::oneshot::Sender<()>,
    tokio::sync::oneshot::Receiver<()>,
);
type HeldDescriptor = (RuntimeHostData, SeatViewTarget, DescriptorGate);
static DESCRIPTOR_GATES: std::sync::Mutex<Vec<HeldDescriptor>> = std::sync::Mutex::new(Vec::new());

pub(crate) fn hold_descriptor_read(
    host: &RuntimeHostData,
    target: SeatViewTarget,
) -> (
    tokio::sync::oneshot::Receiver<()>,
    tokio::sync::oneshot::Sender<()>,
) {
    let (started, observed) = tokio::sync::oneshot::channel();
    let (release, waiting) = tokio::sync::oneshot::channel();
    let mut gates = DESCRIPTOR_GATES.lock().unwrap();
    gates.retain(|(owner, seat, _)| !owner.same_host(host) || *seat != target);
    gates.push((host.clone(), target, (started, waiting)));
    (observed, release)
}

pub(crate) async fn wait_descriptor_read(host: &RuntimeHostData, target: SeatViewTarget) {
    let gate = {
        let mut gates = DESCRIPTOR_GATES.lock().unwrap();
        gates
            .iter()
            .position(|(owner, seat, _)| owner.same_host(host) && *seat == target)
            .map(|index| gates.swap_remove(index).2)
    };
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
