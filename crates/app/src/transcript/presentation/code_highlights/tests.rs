use gpui::Task;
use hull_core::RunId;

use super::{CodeBlock, CodeHighlights};
use crate::transcript::TranscriptMessageKey;

fn key(sequence: u64) -> (TranscriptMessageKey, usize) {
    (
        TranscriptMessageKey::Block {
            run: RunId::new(),
            sequence,
        },
        0,
    )
}

fn block(key: (TranscriptMessageKey, usize), code: &str) -> CodeBlock {
    CodeBlock {
        key,
        code: code.to_owned(),
        grammar: "rust",
    }
}

fn admit(highlights: &mut CodeHighlights, blocks: &[CodeBlock]) -> Vec<CodeBlock> {
    let jobs = highlights.plan(blocks);
    for job in &jobs {
        highlights.insert_pending(job.key, job.code.clone(), Task::ready(()));
    }
    jobs
}

#[test]
fn only_blocks_still_visible_keep_their_entries() {
    let mut highlights = CodeHighlights::default();
    let (kept, dropped) = (key(1), key(2));
    admit(
        &mut highlights,
        &[block(kept, "let a = 1;"), block(dropped, "let b = 2;")],
    );

    let jobs = highlights.plan(&[block(kept, "let a = 1;")]);

    assert!(
        jobs.is_empty(),
        "a visible block with an entry needs no job"
    );
    assert!(highlights.entries.contains_key(&kept));
    assert!(!highlights.entries.contains_key(&dropped));
}

#[test]
fn a_block_whose_text_changed_is_admitted_again_and_its_old_entry_removed() {
    let mut highlights = CodeHighlights::default();
    let block_key = key(1);
    admit(&mut highlights, &[block(block_key, "let a = 1;")]);

    let jobs = highlights.plan(&[block(block_key, "let a = 2;")]);

    assert_eq!(jobs.len(), 1, "changed text needs a new job");
    assert!(!highlights.entries.contains_key(&block_key));
}

#[test]
fn a_stale_job_cannot_store_spans_for_replaced_text() {
    let mut highlights = CodeHighlights::default();
    let block_key = key(1);
    admit(&mut highlights, &[block(block_key, "let a = 1;")]);
    admit(&mut highlights, &[block(block_key, "let a = 2;")]);

    let stored = highlights.complete(block_key, "let a = 1;", Vec::new());

    assert!(!stored, "a result for replaced text must be discarded");
    assert!(highlights.spans_for(block_key, "let a = 2;").is_none());
}

#[test]
fn spans_are_returned_only_for_the_finished_text() {
    let mut highlights = CodeHighlights::default();
    let block_key = key(1);
    admit(&mut highlights, &[block(block_key, "let a = 1;")]);

    assert!(
        highlights.spans_for(block_key, "let a = 1;").is_none(),
        "a pending job shows plain text"
    );
    assert!(highlights.complete(block_key, "let a = 1;", Vec::new()));

    assert!(highlights.spans_for(block_key, "let a = 1;").is_some());
    assert!(
        highlights.spans_for(block_key, "let a = 9;").is_none(),
        "other text never takes this block's colours"
    );
}

#[test]
fn admission_is_bounded_however_many_blocks_are_visible() {
    let mut highlights = CodeHighlights::default();
    let visible: Vec<_> = (0..100)
        .map(|sequence| block(key(sequence), "let a = 1;"))
        .collect();

    let jobs = admit(&mut highlights, &visible);

    assert!(jobs.len() <= 24, "at most 24 jobs, got {}", jobs.len());
    assert_eq!(highlights.entries.len(), jobs.len());
}
