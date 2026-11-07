use super::{CliError, Runtime, TRANSCRIPT_PAGE_BYTES, TRANSCRIPT_PAGE_LIMIT, parse_id};
use hull_core::{EventCursor, ProjectId, RunId, SeatId, TranscriptCursor, ViewAvailability};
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
    let active_run = match seat.current_run {
        ViewAvailability::Available(run) => run,
        _ => None,
    };
    let run = match active_run {
        Some(run) => Some(run),
        None => runtime.latest_run_for_seat(project, seat_id).await?,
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
            "snapshot_cursor": null,
            "high_water_sequence": null,
            "scanned_range": null,
        }));
    };
    let started_after_sequence = transcript_start_sequence(initial_cursor, project, run)?;
    let scan = collect_transcript_pages(
        |cursor| async move {
            runtime
                .transcript_content_page(
                    project,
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
    Ok(json!({
        "project": project,
        "seat": seat_id,
        "run": run,
        "started_after_sequence": started_after_sequence,
        "messages": scan.blocks,
        "next_cursor": scan.next_cursor,
        "omitted_scope": omitted_scope,
        "has_more": scan.snapshot_cursor.map(|_| scan.next_cursor.is_some()),
        "complete": scan.snapshot_cursor.is_some()
            && scan.next_cursor.is_none()
            && scan.partial_error.is_none(),
        "cancelled": scan.cancelled,
        "partial_error": scan.partial_error,
        "restart_required": scan.restart_required
            || ((scan.cancelled || scan.partial_error.is_some())
                && scan.snapshot_cursor.is_none()),
        "snapshot_cursor": scan.snapshot_cursor,
        "high_water_sequence": scan.high_water_sequence,
        "scanned_range": scanned_range,
    }))
}

fn transcript_start_sequence(
    cursor: Option<TranscriptCursor>,
    project: ProjectId,
    run: RunId,
) -> Result<Option<u64>, CliError> {
    let Some(cursor) = cursor else {
        return Ok(None);
    };
    if cursor.project() != project {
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
    blocks: Vec<crate::TranscriptMessageBlock>,
    next_cursor: Option<TranscriptCursor>,
    snapshot_cursor: Option<EventCursor>,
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

fn classify_transcript_page_error(error: &crate::RuntimeError) -> TranscriptPageError {
    match error {
        crate::RuntimeError::Store(error)
            if error.is_kind(&hull_store::StoreError::InvalidTranscriptCursor) =>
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
    Fut: Future<Output = Result<crate::TranscriptContentPage, TranscriptPageError>>,
{
    let mut cursor = initial_cursor;
    let mut blocks = Vec::new();
    let mut snapshot_cursor = initial_cursor.map(TranscriptCursor::snapshot_cursor);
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
                snapshot_cursor = None;
                high_water_sequence = None;
                break;
            }
            Err(TranscriptPageError::Unavailable) => {
                partial_error = Some("transcript_page_unavailable");
                break;
            }
        };

        if let Some(expected_snapshot) = snapshot_cursor {
            if page.snapshot_cursor != expected_snapshot
                || page.high_water_sequence != high_water_sequence
            {
                return Err(CliError(
                    "transcript page changed its snapshot while continuing".into(),
                ));
            }
        } else {
            snapshot_cursor = Some(page.snapshot_cursor);
            high_water_sequence = page.high_water_sequence;
        }

        let next_cursor = page.next_cursor;
        if next_cursor.is_some() && next_cursor == cursor {
            partial_error = Some("transcript_cursor_did_not_advance");
            break;
        }
        blocks.extend(page.blocks);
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
        next_cursor: cursor,
        snapshot_cursor,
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
) -> Result<(String, Vec<Value>, crate::ArtifactRef), CliError> {
    let scan = collect_transcript_pages(
        |cursor| async move {
            runtime
                .transcript_content_page(
                    project,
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
    let mut answer_artifact = None;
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
            answer_artifact = Some(
                runtime
                    .write_message_artifact(project, run, block.sequence, &block.message)
                    .await?,
            );
        }
    }
    let answer = assistant_messages
        .iter()
        .rev()
        .find(|event| event["type"] == "message")
        .and_then(|event| event["text"].as_str())
        .ok_or_else(|| CliError("the run completed without an assistant text response".into()))?
        .to_owned();
    let answer_artifact = answer_artifact
        .ok_or_else(|| CliError("the run completed without an assistant text response".into()))?;
    Ok((answer, assistant_messages, answer_artifact))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{
        ArtifactRef, ContentBlock, ContentHash, Message, MessageId, ProjectRelativePath, Role,
    };

    fn transcript_block(sequence: u64) -> crate::TranscriptMessageBlock {
        let bytes = sequence.to_string();
        let path = ProjectRelativePath::new(format!("transcript/{sequence}.json")).unwrap();
        crate::TranscriptMessageBlock {
            sequence,
            artifact: ArtifactRef {
                path,
                content_hash: ContentHash::sha256(bytes.as_bytes()),
                media_type: Some("application/json".into()),
            },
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
    async fn transcript_scan_crosses_more_than_one_hundred_bounded_pages() {
        let project = ProjectId::new();
        let run = RunId::new();
        let snapshot_cursor = EventCursor::new(900);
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
                    Ok(crate::TranscriptContentPage {
                        project,
                        run,
                        snapshot_cursor,
                        high_water_sequence: Some(high_water),
                        blocks: vec![transcript_block(sequence)],
                        next_cursor: (sequence < high_water).then(|| {
                            TranscriptCursor::new(
                                project,
                                run,
                                Some(sequence),
                                high_water,
                                snapshot_cursor,
                            )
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
        assert_eq!(scan.snapshot_cursor, Some(snapshot_cursor));
        assert_eq!(scan.high_water_sequence, Some(high_water));
        assert!(scan.next_cursor.is_none());
        assert!(!scan.cancelled);
    }

    #[tokio::test]
    async fn cancelled_transcript_scan_returns_the_exact_next_page_cursor() {
        let project = ProjectId::new();
        let run = RunId::new();
        let snapshot_cursor = EventCursor::new(42);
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
                    Ok(crate::TranscriptContentPage {
                        project,
                        run,
                        snapshot_cursor,
                        high_water_sequence: Some(2),
                        blocks: vec![transcript_block(1)],
                        next_cursor: Some(TranscriptCursor::new(
                            project,
                            run,
                            Some(1),
                            2,
                            snapshot_cursor,
                        )),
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
            Some(TranscriptCursor::new(
                project,
                run,
                Some(1),
                2,
                snapshot_cursor,
            ))
        );
        assert_eq!(scan.snapshot_cursor, Some(snapshot_cursor));
        assert_eq!(scan.high_water_sequence, Some(2));
        assert!(scan.cancelled);
    }
}
