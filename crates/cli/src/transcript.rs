use super::{CliError, Runtime, TRANSCRIPT_PAGE_BYTES, TRANSCRIPT_PAGE_LIMIT, parse_id};
use hull_core::{ProjectId, RunId, SeatId, TranscriptCursor};
use serde_json::{Value, json};
use std::future::Future;
use tokio_util::sync::CancellationToken;

pub(super) async fn transcript(
    runtime: &Runtime,
    project: ProjectId,
    seat_id: &str,
    initial_cursor: Option<TranscriptCursor>,
    cancellation: CancellationToken,
) -> Result<Value, CliError> {
    let seat_id = parse_id::<SeatId>(seat_id, "seat")?;
    let snapshot = runtime
        .seat_view_snapshot(project, super::ROSTER_LIMIT)
        .await?;
    let seat = snapshot
        .seats
        .iter()
        .find(|seat| seat.seat == seat_id)
        .ok_or_else(|| CliError("seat was not found in this project".into()))?;
    let active_run = seat.current_run.ok().flatten();
    let run = match active_run {
        Some(run) => Some(run),
        None => runtime.latest_run_for_seat(Some(project), seat_id).await?,
    };
    let Some(run) = run else {
        if initial_cursor.is_some() {
            return Err(CliError(
                "transcript cursor does not match this seat's current run".into(),
            ));
        }
        return Ok(json!({
            "project": project,
            "seat": seat_id,
            "messages": [],
            "next_cursor": null,
            "has_more": false,
            "complete": true,
            "cancelled": false,
            "restart_required": false,
            "high_water_sequence": null,
            "scanned_range": null,
        }));
    };
    let started_after_sequence = transcript_start_sequence(initial_cursor, project, run)?;
    let scan = collect_transcript_pages(
        |cursor| async move {
            runtime
                .transcript_content_page(
                    Some(project),
                    run,
                    cursor,
                    TRANSCRIPT_PAGE_LIMIT,
                    TRANSCRIPT_PAGE_BYTES,
                )
                .await
                .map_err(|error| classify_transcript_page_error(&error))
        },
        initial_cursor,
        Some(1),
        cancellation,
    )
    .await?;
    let scanned_range = match (
        scan.blocks.first().map(|block| block.sequence),
        scan.blocks.last().map(|block| block.sequence),
    ) {
        (Some(first), Some(last)) => {
            Some(json!({ "first_sequence": first, "last_sequence": last }))
        }
        _ => None,
    };
    let omitted_scope = scan.next_cursor.map(|cursor| {
        json!({
            "after_sequence": cursor.after_sequence(),
            "through_high_water_sequence": cursor.high_water_sequence(),
        })
    });
    let messages = hull_runtime::transcript_blocks_without_repeated_hook_configuration_diagnostics(
        std::iter::empty::<&hull_core::Message>(),
        scan.blocks,
    );
    let has_fragment = !scan.fragments.is_empty();
    let mut response = json!({
        "project": project,
        "seat": seat_id,
        "run": run,
        "started_after_sequence": started_after_sequence,
        "messages": messages,
        "next_cursor": scan.next_cursor,
        "omitted_scope": omitted_scope,
        "has_more": scan.observed.then_some(scan.next_cursor.is_some()),
        "complete": scan.observed
            && scan.next_cursor.is_none()
            && scan.partial_error.is_none()
            && !has_fragment,
        "cancelled": scan.cancelled,
        "partial_error": scan.partial_error,
        "restart_required": scan.restart_required
            || ((scan.cancelled || scan.partial_error.is_some())
                && !scan.observed),
        "high_water_sequence": scan.high_water_sequence,
        "scanned_range": scanned_range,
    });
    if has_fragment && let Value::Object(fields) = &mut response {
        fields.insert("unverified_json_fragments".into(), json!(scan.fragments));
        fields.insert("fragment_notice".into(), json!("Fragments are raw JSON, not messages. Concatenate in order and validate the full message before use; full assembly uses memory proportional to the message size."));
    }
    Ok(response)
}

fn transcript_start_sequence(
    cursor: Option<TranscriptCursor>,
    project: ProjectId,
    run: RunId,
) -> Result<Option<u64>, CliError> {
    let Some(cursor) = cursor else {
        return Ok(None);
    };
    if cursor.project() != Some(project) {
        return Err(CliError(
            "transcript cursor belongs to another project".into(),
        ));
    }
    if cursor.run() != run {
        return Err(CliError(
            "transcript cursor does not match this seat's current run".into(),
        ));
    }
    Ok(cursor.after_sequence())
}

struct TranscriptScan {
    blocks: Vec<hull_runtime::TranscriptMessageBlock>,
    fragments: Vec<hull_core::TranscriptJsonFragment>,
    next_cursor: Option<TranscriptCursor>,
    observed: bool,
    high_water_sequence: Option<u64>,
    cancelled: bool,
    partial_error: Option<&'static str>,
    restart_required: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TranscriptPageError {
    InvalidCursor,
    Unavailable,
}

fn classify_transcript_page_error(error: &hull_runtime::RuntimeError) -> TranscriptPageError {
    match error {
        hull_runtime::RuntimeError::Store(error)
            if error.is_kind(&hull_runtime::StoreError::InvalidTranscriptCursor) =>
        {
            TranscriptPageError::InvalidCursor
        }
        _ => TranscriptPageError::Unavailable,
    }
}

async fn collect_transcript_pages<F, Fut>(
    mut fetch_page: F,
    initial_cursor: Option<TranscriptCursor>,
    page_budget: Option<usize>,
    cancellation: CancellationToken,
) -> Result<TranscriptScan, CliError>
where
    F: FnMut(Option<TranscriptCursor>) -> Fut,
    Fut: Future<Output = Result<hull_runtime::TranscriptContentPage, TranscriptPageError>>,
{
    let mut cursor = initial_cursor;
    let mut blocks = Vec::new();
    let mut fragments = Vec::new();
    let mut observed = initial_cursor.is_some();
    let mut high_water_sequence = initial_cursor.map(TranscriptCursor::high_water_sequence);
    let mut cancelled = false;
    let mut partial_error = None;
    let mut restart_required = false;
    let mut pages_read = 0;

    loop {
        let result = tokio::select! {
            () = cancellation.cancelled() => {
                cancelled = true;
                break;
            }
            page = fetch_page(cursor) => page,
        };
        let page = match result {
            Ok(page) => page,
            Err(TranscriptPageError::InvalidCursor) => {
                partial_error = Some("transcript_cursor_invalid");
                restart_required = true;
                cursor = None;
                observed = false;
                high_water_sequence = None;
                break;
            }
            Err(TranscriptPageError::Unavailable) => {
                partial_error = Some("transcript_page_unavailable");
                break;
            }
        };

        if observed && page.high_water_sequence != high_water_sequence {
            return Err(CliError(
                "transcript page changed its snapshot while continuing".into(),
            ));
        }
        observed = true;
        high_water_sequence = page.high_water_sequence;

        let next_cursor = page.next_cursor;
        if next_cursor.is_some() && next_cursor == cursor {
            partial_error = Some("transcript_cursor_did_not_advance");
            break;
        }
        blocks.extend(page.blocks);
        if let Some(fragment) = page.fragment {
            if page_budget.is_none() {
                return Err(CliError("assistant transcript contains an oversized message; use paged transcript output to assemble and validate it".into()));
            }
            fragments.push(fragment);
        }
        pages_read += 1;
        cursor = next_cursor;
        if cursor.is_none() || page_budget.is_some_and(|budget| pages_read >= budget) {
            break;
        }
        if cancellation.is_cancelled() {
            cancelled = true;
            break;
        }
    }

    Ok(TranscriptScan {
        blocks,
        fragments,
        next_cursor: cursor,
        observed,
        high_water_sequence,
        cancelled,
        partial_error,
        restart_required,
    })
}

pub(super) async fn pipe_assistant_transcript(
    runtime: &Runtime,
    project: ProjectId,
    run: RunId,
) -> Result<(String, Vec<Value>, hull_core::Message), CliError> {
    let scan = collect_transcript_pages(
        |cursor| async move {
            runtime
                .transcript_content_page(
                    Some(project),
                    run,
                    cursor,
                    TRANSCRIPT_PAGE_LIMIT,
                    TRANSCRIPT_PAGE_BYTES,
                )
                .await
                .map_err(|error| classify_transcript_page_error(&error))
        },
        None,
        None,
        CancellationToken::new(),
    )
    .await?;
    if let Some(reason) = scan.partial_error {
        return Err(CliError(format!(
            "assistant transcript read was incomplete: {reason}"
        )));
    }
    let mut assistant_messages = Vec::new();
    let mut answer_message = None;
    for block in scan.blocks {
        if block.message.role() != hull_core::Role::Assistant {
            continue;
        }
        let mut message_text = String::new();
        for content in block.message.content() {
            match content {
                hull_core::ContentBlock::Text { text } => message_text.push_str(text),
                hull_core::ContentBlock::ToolCall(call) => assistant_messages.push(json!({
                    "type": "tool_call",
                    "name": call.name(),
                    "arguments": call.arguments(),
                })),
                hull_core::ContentBlock::Image { .. } | hull_core::ContentBlock::ToolResult(_) => {}
            }
        }
        if !message_text.is_empty() {
            assistant_messages.push(json!({"type": "message", "text": message_text}));
            answer_message = Some(block.message);
        }
    }
    let answer = assistant_messages
        .iter()
        .rev()
        .find(|event| event["type"] == "message")
        .and_then(|event| event["text"].as_str())
        .ok_or_else(|| CliError("the run completed without an assistant text response".into()))?
        .to_owned();
    let answer_message = answer_message
        .ok_or_else(|| CliError("the run completed without an assistant text response".into()))?;
    Ok((answer, assistant_messages, answer_message))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{ContentBlock, Message, MessageId, Role};

    fn transcript_block(sequence: u64) -> hull_runtime::TranscriptMessageBlock {
        hull_runtime::TranscriptMessageBlock {
            sequence,
            message: Message::new(
                MessageId::new(),
                Role::Assistant,
                vec![ContentBlock::Text {
                    text: format!("page {sequence}"),
                }],
            ),
            committed_at: None,
        }
    }

    #[tokio::test]
    async fn malformed_fragment_is_never_accepted_as_a_pipe_message() {
        let project = ProjectId::new();
        let run = RunId::new();
        let fragment = hull_core::TranscriptJsonFragment {
            sequence: 0,
            message: MessageId::new(),
            offset: 0,
            total_bytes: 1,
            json: "{".into(),
            final_fragment: true,
            committed_at: None,
        };
        let result = collect_transcript_pages(
            |_| {
                let fragment = fragment.clone();
                async move {
                    Ok(hull_runtime::TranscriptContentPage {
                        project: Some(project),
                        run,
                        high_water_sequence: Some(0),
                        blocks: Vec::new(),
                        fragment: Some(fragment),
                        next_cursor: None,
                    })
                }
            },
            None,
            None,
            CancellationToken::new(),
        )
        .await;
        assert!(
            result.is_err(),
            "unverified JSON must not become a pipe answer"
        );
    }

    #[tokio::test]
    async fn transcript_scan_crosses_more_than_one_hundred_bounded_pages() {
        let project = ProjectId::new();
        let run = RunId::new();
        let high_water = 101;
        let mut requests = 0_u64;

        let scan = collect_transcript_pages(
            |cursor| {
                let index = requests;
                requests += 1;
                async move {
                    assert_eq!(
                        cursor.and_then(TranscriptCursor::after_sequence),
                        (index > 0).then_some(index)
                    );
                    let sequence = index + 1;
                    Ok(hull_runtime::TranscriptContentPage {
                        project: Some(project),
                        run,
                        high_water_sequence: Some(high_water),
                        blocks: vec![transcript_block(sequence)],
                        fragment: None,
                        next_cursor: (sequence < high_water).then(|| {
                            TranscriptCursor::new(Some(project), run, Some(sequence), high_water)
                        }),
                    })
                }
            },
            None,
            None,
            CancellationToken::new(),
        )
        .await
        .unwrap();

        assert_eq!(requests, 101);
        assert_eq!(scan.blocks.len(), 101);
        assert_eq!(scan.blocks.first().unwrap().sequence, 1);
        assert_eq!(scan.blocks.last().unwrap().sequence, high_water);
        assert!(scan.observed);
        assert_eq!(scan.high_water_sequence, Some(high_water));
        assert!(scan.next_cursor.is_none());
        assert!(!scan.cancelled);
    }

    #[tokio::test]
    async fn cancelled_transcript_scan_returns_the_exact_next_page_cursor() {
        let project = ProjectId::new();
        let run = RunId::new();
        let cancellation = CancellationToken::new();
        let fetch_cancellation = cancellation.clone();
        let mut requests = 0;

        let scan = collect_transcript_pages(
            |cursor| {
                requests += 1;
                let cancellation = fetch_cancellation.clone();
                async move {
                    if cursor.is_some() {
                        cancellation.cancel();
                        return std::future::pending().await;
                    }
                    Ok(hull_runtime::TranscriptContentPage {
                        project: Some(project),
                        run,
                        high_water_sequence: Some(2),
                        blocks: vec![transcript_block(1)],
                        fragment: None,
                        next_cursor: Some(TranscriptCursor::new(Some(project), run, Some(1), 2)),
                    })
                }
            },
            None,
            None,
            cancellation,
        )
        .await
        .unwrap();

        assert_eq!(requests, 2);
        assert_eq!(
            scan.blocks
                .iter()
                .map(|block| block.sequence)
                .collect::<Vec<_>>(),
            vec![1]
        );
        assert_eq!(
            scan.next_cursor,
            Some(TranscriptCursor::new(Some(project), run, Some(1), 2,))
        );
        assert!(scan.observed);
        assert_eq!(scan.high_water_sequence, Some(2));
        assert!(scan.cancelled);
    }
}
