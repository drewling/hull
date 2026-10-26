use super::{
    CliError, Runtime, STARTUP_LIMIT, TRANSCRIPT_PAGE_BYTES, TRANSCRIPT_PAGE_LIMIT, parse_id,
};
use hull_core::{EventCursor, ProjectId, RunId, SeatId, TranscriptCursor, ViewAvailability};
use serde_json::{Value, json};
use std::future::Future;
use tokio_util::sync::CancellationToken;

pub(super) async fn transcript(
    runtime: &Runtime,
    project: ProjectId,
    seat_id: &str,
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
        None => runtime
            .startup_snapshot(project, STARTUP_LIMIT)
            .await?
            .runs
            .into_iter()
            .rev()
            .find(|record| record.context.owner.seat == seat_id)
            .map(|record| record.context.run),
    };
    let Some(run) = run else {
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
    Ok(json!({
        "project": project,
        "seat": seat_id,
        "run": run,
        "messages": scan.blocks,
        "next_cursor": scan.next_cursor,
        "has_more": scan.snapshot_cursor.map(|_| scan.next_cursor.is_some()),
        "complete": scan.snapshot_cursor.is_some() && scan.next_cursor.is_none(),
        "cancelled": scan.cancelled,
        "restart_required": scan.cancelled && scan.snapshot_cursor.is_none(),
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
}

async fn collect_transcript_pages<F, Fut>(
    mut fetch_page: F,
    cancellation: CancellationToken,
) -> Result<TranscriptScan, CliError>
where
    F: FnMut(Option<TranscriptCursor>) -> Fut,
    Fut: Future<Output = Result<crate::TranscriptContentPage, CliError>>,
{
    let mut cursor = None;
    let mut blocks = Vec::new();
    let mut snapshot_cursor = None;
    let mut high_water_sequence = None;
    let mut cancelled = false;

    loop {
        let page = tokio::select! {
            () = cancellation.cancelled() => {
                cancelled = true;
                break;
            }
            page = fetch_page(cursor) => page?,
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
            return Err(CliError("transcript cursor did not advance".into()));
        }
        blocks.extend(page.blocks);
        cursor = next_cursor;
        if cursor.is_none() {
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
