use gpui::Task;
use hull_core::RunId;

use super::{CodeBlock, CodeHighlights, code_blocks_in};
use crate::transcript::TranscriptMessageKey;

const PALETTE: [u32; 20] = [1; 20];
const OTHER_PALETTE: [u32; 20] = [2; 20];

fn message(sequence: u64) -> TranscriptMessageKey {
    TranscriptMessageKey::Block {
        run: RunId::new(),
        sequence,
    }
}

fn block(
    message: TranscriptMessageKey,
    code: &str,
    grammar: &'static str,
    palette: [u32; 20],
) -> CodeBlock {
    CodeBlock {
        key: (message, 0),
        code: code.to_owned(),
        grammar,
        palette,
    }
}

/// Plans the blocks and starts a pending entry for each job, as the view does.
fn admit(highlights: &mut CodeHighlights, blocks: &[CodeBlock]) -> Vec<CodeBlock> {
    let jobs = highlights.plan(blocks);
    for job in &jobs {
        highlights.insert_pending(job.clone(), Task::ready(()));
    }
    jobs
}

#[test]
fn only_blocks_still_visible_keep_their_entries() {
    let mut highlights = CodeHighlights::default();
    let (kept, dropped) = (message(1), message(2));
    let kept_block = block(kept, "let a = 1;", "rust", PALETTE);
    admit(
        &mut highlights,
        &[
            kept_block.clone(),
            block(dropped, "let b = 2;", "rust", PALETTE),
        ],
    );

    let jobs = highlights.plan(&[kept_block]);

    assert!(jobs.is_empty(), "a visible identical block needs no job");
    assert!(highlights.entries.contains_key(&(kept, 0)));
    assert!(!highlights.entries.contains_key(&(dropped, 0)));
}

#[test]
fn a_changed_text_is_admitted_again_and_its_old_entry_removed() {
    let mut highlights = CodeHighlights::default();
    let key = message(1);
    admit(
        &mut highlights,
        &[block(key, "let a = 1;", "rust", PALETTE)],
    );

    let jobs = highlights.plan(&[block(key, "let a = 2;", "rust", PALETTE)]);

    assert_eq!(jobs.len(), 1, "changed text needs a new job");
    assert!(!highlights.entries.contains_key(&(key, 0)));
}

#[test]
fn a_changed_language_is_admitted_again_and_never_shows_the_old_colours() {
    let mut highlights = CodeHighlights::default();
    let key = message(1);
    let rust = block(key, "let a = 1;", "rust", PALETTE);
    admit(&mut highlights, std::slice::from_ref(&rust));
    assert!(highlights.complete(&rust, Vec::new()));

    let bash = block(key, "let a = 1;", "bash", PALETTE);
    let jobs = admit(&mut highlights, std::slice::from_ref(&bash));

    assert_eq!(jobs.len(), 1, "a language change needs a new job");
    assert!(
        highlights
            .spans_for((key, 0), "let a = 1;", "rust", &PALETTE)
            .is_none(),
        "the old grammar's spans must not be returned"
    );
}

#[test]
fn a_theme_change_is_admitted_again_and_never_shows_the_old_colours() {
    let mut highlights = CodeHighlights::default();
    let key = message(1);
    let light = block(key, "let a = 1;", "rust", PALETTE);
    admit(&mut highlights, std::slice::from_ref(&light));
    assert!(highlights.complete(&light, Vec::new()));
    assert!(
        highlights
            .spans_for((key, 0), "let a = 1;", "rust", &PALETTE)
            .is_some()
    );

    let dark = block(key, "let a = 1;", "rust", OTHER_PALETTE);
    let jobs = admit(&mut highlights, std::slice::from_ref(&dark));

    assert_eq!(jobs.len(), 1, "a theme change needs a new job");
    assert!(
        highlights
            .spans_for((key, 0), "let a = 1;", "rust", &PALETTE)
            .is_none()
    );
}

#[test]
fn a_stale_job_cannot_store_spans_for_replaced_text() {
    let mut highlights = CodeHighlights::default();
    let key = message(1);
    let old = block(key, "let a = 1;", "rust", PALETTE);
    admit(&mut highlights, std::slice::from_ref(&old));
    admit(
        &mut highlights,
        &[block(key, "let a = 2;", "rust", PALETTE)],
    );

    assert!(
        !highlights.complete(&old, Vec::new()),
        "a result for replaced text is discarded"
    );
    assert!(
        highlights
            .spans_for((key, 0), "let a = 2;", "rust", &PALETTE)
            .is_none()
    );
}

#[test]
fn spans_are_returned_only_for_the_finished_identical_block() {
    let mut highlights = CodeHighlights::default();
    let key = message(1);
    let pending = block(key, "let a = 1;", "rust", PALETTE);
    admit(&mut highlights, std::slice::from_ref(&pending));

    assert!(
        highlights
            .spans_for((key, 0), "let a = 1;", "rust", &PALETTE)
            .is_none(),
        "a pending job shows plain text"
    );
    assert!(highlights.complete(&pending, Vec::new()));
    assert!(
        highlights
            .spans_for((key, 0), "let a = 1;", "rust", &PALETTE)
            .is_some()
    );
    assert!(
        highlights
            .spans_for((key, 0), "let a = 9;", "rust", &PALETTE)
            .is_none()
    );
}

#[test]
fn admission_is_bounded_however_many_blocks_are_visible() {
    let mut highlights = CodeHighlights::default();
    let visible: Vec<_> = (0..100)
        .map(|sequence| block(message(sequence), "let a = 1;", "rust", PALETTE))
        .collect();

    let jobs = admit(&mut highlights, &visible);

    assert_eq!(jobs.len(), 24, "admission stops at the window");
    assert_eq!(highlights.entries.len(), 24);
}

#[test]
fn one_message_with_many_fences_is_enumerated_only_to_the_window() {
    let fence = "```rust\nfn a() {}\n```\n";
    let body = fence.repeat(100);

    let blocks = code_blocks_in(message(1), &body, PALETTE, 24);

    assert_eq!(blocks.len(), 24, "enumeration stops at the window");
    let indices: Vec<usize> = blocks.iter().map(|block| block.key.1).collect();
    assert_eq!(
        indices,
        (0..24).collect::<Vec<_>>(),
        "the window is the first fences, in order"
    );
}

#[test]
fn an_unknown_language_or_an_oversized_fence_is_never_admitted() {
    let body = format!(
        "```text\nplain\n```\n```rust\n{}\n```\n",
        "x".repeat(20_000)
    );

    let blocks = code_blocks_in(message(1), &body, PALETTE, 24);

    assert!(blocks.is_empty(), "plain and oversized fences stay plain");
}
