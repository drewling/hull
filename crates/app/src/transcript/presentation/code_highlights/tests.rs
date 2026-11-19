use gpui::{Bounds, Task, point, px, size};
use hull_core::RunId;

use super::{CodeBlock, CodeHighlights, visible_blocks};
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
    CodeBlock::new((message, 0), code.to_owned(), grammar, palette)
}

/// A block painted at vertical offset `top` with the given height.
fn painted(block: CodeBlock, top: f32, height: f32) -> (CodeBlock, Bounds<gpui::Pixels>) {
    (
        block,
        Bounds::new(point(px(0.), px(top)), size(px(400.), px(height))),
    )
}

fn viewport(top: f32, height: f32) -> Bounds<gpui::Pixels> {
    Bounds::new(point(px(0.), px(top)), size(px(400.), px(height)))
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
fn admission_follows_the_blocks_on_screen_as_the_viewport_moves() {
    // Twenty tall blocks stacked in one message, each 100px high, at offsets 0..2000.
    let recorded: Vec<_> = (0..20)
        .map(|index| {
            painted(
                CodeBlock::new(
                    (message(1), index),
                    format!("fn f{index}() {{}}"),
                    "rust",
                    PALETTE,
                ),
                index as f32 * 100.0,
                100.0,
            )
        })
        .collect();

    let top: Vec<_> = visible_blocks(&recorded, viewport(0.0, 250.0))
        .iter()
        .map(|block| block.key.1)
        .collect();
    let bottom: Vec<_> = visible_blocks(&recorded, viewport(1500.0, 250.0))
        .iter()
        .map(|block| block.key.1)
        .collect();

    assert_eq!(
        top,
        vec![0, 1, 2],
        "blocks 0 to 2 intersect the top of the viewport"
    );
    assert_eq!(
        bottom,
        vec![15, 16, 17],
        "scrolling to the bottom admits the blocks there"
    );
}

#[test]
fn admission_is_bounded_however_many_blocks_are_on_screen() {
    let mut highlights = CodeHighlights::default();
    let recorded: Vec<_> = (0..100)
        .map(|index| {
            painted(
                block(message(index), "let a = 1;", "rust", PALETTE),
                0.0,
                10.0,
            )
        })
        .collect();

    let visible = visible_blocks(&recorded, viewport(0.0, 500.0));
    let jobs = admit(&mut highlights, &visible);

    assert_eq!(visible.len(), 24, "the selection stops at the window");
    assert_eq!(jobs.len(), 24);
    assert_eq!(highlights.entries.len(), 24);
}
