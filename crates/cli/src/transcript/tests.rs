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
