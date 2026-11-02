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
    if let Some(cursor) = initial_cursor {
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
    }
    let started_after_sequence = initial_cursor.and_then(TranscriptCursor::after_sequence);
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
                .map_err(CliError::from)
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
        "restart_required": (scan.cancelled || scan.partial_error.is_some())
            && scan.snapshot_cursor.is_none(),
        "snapshot_cursor": scan.snapshot_cursor,
        "high_water_sequence": scan.high_water_sequence,
        "scanned_range": scanned_range,
    }))
}

struct TranscriptScan {
    blocks: Vec<crate::TranscriptMessageBlock>,
    next_cursor: Option<TranscriptCursor>,
    snapshot_cursor: Option<EventCursor>,
    high_water_sequence: Option<u64>,
    cancelled: bool,
    partial_error: Option<&'static str>,
}

async fn collect_transcript_pages<F, Fut>(
    mut fetch_page: F,
    initial_cursor: Option<TranscriptCursor>,
    page_budget: Option<usize>,
    cancellation: CancellationToken,
) -> Result<TranscriptScan, CliError>
where
    F: FnMut(Option<TranscriptCursor>) -> Fut,
    Fut: Future<Output = Result<crate::TranscriptContentPage, CliError>>,
{
    let mut cursor = initial_cursor;
    let mut blocks = Vec::new();
    let mut snapshot_cursor = initial_cursor.map(TranscriptCursor::snapshot_cursor);
    let mut high_water_sequence = initial_cursor.map(TranscriptCursor::high_water_sequence);
    let mut cancelled = false;
    let mut partial_error = None;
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
            Err(_) => {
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
    })
}

pub(super) async fn pipe_assistant_transcript(
    runtime: &Runtime,
    project: ProjectId,
    run: RunId,
) -> Result<(String, Vec<Value>), CliError> {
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
                .map_err(CliError::from)
        },
        None,
        None,
        CancellationToken::new(),
    )
    .await?;
    let mut assistant_messages = Vec::new();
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
        }
    }
    let answer = assistant_messages
        .iter()
        .rev()
        .find(|event| event["type"] == "message")
        .and_then(|event| event["text"].as_str())
        .ok_or_else(|| CliError("the run completed without an assistant text response".into()))?
        .to_owned();
    Ok((answer, assistant_messages))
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
    async fn bounded_transcript_page_resumes_at_the_exact_next_sequence() {
        let project = ProjectId::new();
        let run = RunId::new();
        let snapshot_cursor = EventCursor::new(42);
        let cursor = TranscriptCursor::new(project, run, Some(1), 2, snapshot_cursor);
        let first = collect_transcript_pages(
            |after| async move {
                assert_eq!(after, None);
                Ok(crate::TranscriptContentPage {
                    project,
                    run,
                    snapshot_cursor,
                    high_water_sequence: Some(2),
                    blocks: vec![transcript_block(1)],
                    next_cursor: Some(cursor),
                })
            },
            None,
            Some(1),
            CancellationToken::new(),
        )
        .await
        .unwrap();

        assert_eq!(first.blocks.len(), 1);
        assert_eq!(first.blocks[0].sequence, 1);
        assert_eq!(first.next_cursor, Some(cursor));

        let second = collect_transcript_pages(
            |after| async move {
                assert_eq!(after, Some(cursor));
                Ok(crate::TranscriptContentPage {
                    project,
                    run,
                    snapshot_cursor,
                    high_water_sequence: Some(2),
                    blocks: vec![transcript_block(2)],
                    next_cursor: None,
                })
            },
            Some(cursor),
            Some(1),
            CancellationToken::new(),
        )
        .await
        .unwrap();

        assert_eq!(second.blocks.len(), 1);
        assert_eq!(second.blocks[0].sequence, 2);
        assert!(second.next_cursor.is_none());
        assert_eq!(second.snapshot_cursor, Some(snapshot_cursor));
        assert_eq!(second.high_water_sequence, Some(2));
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

        let resume_cursor = scan.next_cursor.unwrap();
        let resumed = collect_transcript_pages(
            |cursor| async move {
                assert_eq!(cursor, Some(resume_cursor));
                Ok(crate::TranscriptContentPage {
                    project,
                    run,
                    snapshot_cursor,
                    high_water_sequence: Some(2),
                    blocks: vec![transcript_block(2)],
                    next_cursor: None,
                })
            },
            Some(resume_cursor),
            Some(1),
            CancellationToken::new(),
        )
        .await
        .unwrap();

        assert_eq!(
            resumed
                .blocks
                .iter()
                .map(|block| block.sequence)
                .collect::<Vec<_>>(),
            vec![2]
        );
        assert_eq!(resumed.snapshot_cursor, Some(snapshot_cursor));
        assert_eq!(resumed.high_water_sequence, Some(2));
        assert!(resumed.next_cursor.is_none());
        assert!(resumed.partial_error.is_none());
    }

    #[tokio::test]
    async fn transcript_page_error_preserves_the_exact_retry_cursor_and_prior_scope() {
        let project = ProjectId::new();
        let run = RunId::new();
        let snapshot_cursor = EventCursor::new(42);
        let cursor = TranscriptCursor::new(project, run, Some(1), 3, snapshot_cursor);

        let scan = collect_transcript_pages(
            |_| async { Err(CliError("synthetic read failure".into())) },
            Some(cursor),
            Some(1),
            CancellationToken::new(),
        )
        .await
        .unwrap();

        assert!(scan.blocks.is_empty());
        assert_eq!(scan.next_cursor, Some(cursor));
        assert_eq!(scan.snapshot_cursor, Some(snapshot_cursor));
        assert_eq!(scan.high_water_sequence, Some(3));
        assert_eq!(scan.partial_error, Some("transcript_page_unavailable"));
        assert!(!scan.cancelled);
    }
}
