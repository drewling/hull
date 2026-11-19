//! Colour for the transcript's code blocks, computed off the UI thread for the blocks on screen.
//!
//! The list reports its visible rows after each prepaint. Only those rows' code blocks are admitted.
//! Each admitted block runs one background highlight job, and render shows plain text until the job
//! finishes. Dropping an entry's task cancels a job that has not started; a job already running
//! finishes, and its result is discarded if the block's text has changed.

use std::collections::HashMap;

use gpui::{Context, Task};

use super::code_syntax::{self, MAX_HIGHLIGHT_BYTES, Spans, SyntaxPalette};
use super::{TranscriptSegment, transcript_display_message, transcript_segments};
use crate::theme::ActiveHullTheme as _;
use crate::transcript::{TranscriptMessageKey, TranscriptRow, TranscriptRowKind, TranscriptView};

/// The most code blocks that may hold a job or a result at once.
// why: the viewport shows about this many blocks. Admitting every loaded block would queue one job
// per block as the user scrolls back through history (review of #3622: bounded queued work).
const MAX_CODE_HIGHLIGHTS: usize = 24;

/// A transcript message and the position of one of its code blocks.
pub(in crate::transcript) type CodeBlockKey = (TranscriptMessageKey, usize);

/// Everything that decides a block's colours. Cached spans are reused only for an identical block,
/// so a changed language or theme never shows the old colours.
#[derive(Clone, PartialEq)]
pub(in crate::transcript) struct CodeBlock {
    key: CodeBlockKey,
    code: String,
    grammar: &'static str,
    palette: [u32; 20],
}

impl CodeBlock {
    fn matches(&self, code: &str, grammar: &str, palette: &[u32; 20]) -> bool {
        self.code == code && self.grammar == grammar && &self.palette == palette
    }
}

/// Highlight state for the visible code blocks. The view owns it; render reads it.
#[derive(Default)]
pub(in crate::transcript) struct CodeHighlights {
    entries: HashMap<CodeBlockKey, Entry>,
}

struct Entry {
    block: CodeBlock,
    state: EntryState,
}

enum EntryState {
    Pending(Task<()>),
    Ready(Spans),
}

impl CodeHighlights {
    /// Colour spans for exactly this block, once its job has finished.
    pub(in crate::transcript) fn spans_for(
        &self,
        key: CodeBlockKey,
        code: &str,
        grammar: &str,
        palette: &[u32; 20],
    ) -> Option<&Spans> {
        let entry = self.entries.get(&key)?;
        match &entry.state {
            EntryState::Ready(spans) if entry.block.matches(code, grammar, palette) => Some(spans),
            _ => None,
        }
    }

    /// Keeps the entries of blocks that are still visible and identical, drops the rest (which
    /// cancels their queued jobs), and returns the visible blocks that still need a job.
    fn plan(&mut self, visible: &[CodeBlock]) -> Vec<CodeBlock> {
        let visible = visible
            .get(..visible.len().min(MAX_CODE_HIGHLIGHTS))
            .unwrap_or(visible);
        self.entries
            .retain(|_, entry| visible.contains(&entry.block));
        visible
            .iter()
            .filter(|block| {
                !self
                    .entries
                    .get(&block.key)
                    .is_some_and(|e| e.block == **block)
            })
            .cloned()
            .collect()
    }

    fn insert_pending(&mut self, block: CodeBlock, task: Task<()>) {
        let key = block.key;
        self.entries.insert(
            key,
            Entry {
                block,
                state: EntryState::Pending(task),
            },
        );
    }

    /// Stores a finished job's spans when the block still awaits a job for exactly this block. A
    /// result for a replaced block returns `false` and changes nothing. A job that started for an
    /// identical block produces identical spans, so it is harmless and needs no job counter.
    fn complete(&mut self, block: &CodeBlock, spans: Spans) -> bool {
        let Some(entry) = self.entries.get_mut(&block.key) else {
            return false;
        };
        if entry.block != *block || !matches!(entry.state, EntryState::Pending(_)) {
            return false;
        }
        // The job's own task is still running this completion, so detach it rather than drop it.
        if let EntryState::Pending(task) =
            std::mem::replace(&mut entry.state, EntryState::Ready(spans))
        {
            task.detach();
        }
        true
    }
}

fn row_key(row: &TranscriptRow) -> TranscriptMessageKey {
    match &row.kind {
        TranscriptRowKind::Prompt { task, index, .. } => TranscriptMessageKey::Prompt {
            run: row.run,
            task: *task,
            index: *index,
        },
        TranscriptRowKind::Block(block) => TranscriptMessageKey::Block {
            run: row.run,
            sequence: block.sequence,
        },
    }
}

/// The first `limit` highlightable code blocks of one message body, numbered as render numbers them.
/// Enumeration stops at the limit, so a message with many fences costs no more than the window.
fn code_blocks_in(
    message: TranscriptMessageKey,
    body: &str,
    palette: [u32; 20],
    limit: usize,
) -> Vec<CodeBlock> {
    let mut blocks = Vec::new();
    let mut code_index = 0;
    for segment in transcript_segments(body) {
        if blocks.len() >= limit {
            break;
        }
        let TranscriptSegment::Code { text, language } = segment else {
            continue;
        };
        let index = code_index;
        code_index += 1;
        if text.len() > MAX_HIGHLIGHT_BYTES {
            continue;
        }
        if let Some(grammar) = language.as_deref().and_then(code_syntax::grammar_name) {
            blocks.push(CodeBlock {
                key: (message, index),
                code: text,
                grammar,
                palette,
            });
        }
    }
    blocks
}

impl TranscriptView {
    /// Admits the code blocks of the visible rows, starts their jobs and drops the other entries.
    /// The walk starts at the list's scroll top and stops at the first row not visible, so the work
    /// is bounded by the viewport rather than by the loaded history.
    pub(super) fn update_code_highlights(&mut self, cx: &mut Context<Self>) {
        let theme = cx.hull_theme();
        let palette = SyntaxPalette::from_theme(&theme).identity();
        let mut visible = Vec::new();
        let mut index = self.list.logical_scroll_top().item_ix;
        while visible.len() < MAX_CODE_HIGHLIGHTS {
            if self.list.item_is_below_viewport(index) != Some(false) {
                break;
            }
            let Some(row) = self.rows.get(index) else {
                break;
            };
            if let Some((_, body)) = transcript_display_message(row.message()) {
                let remaining = MAX_CODE_HIGHLIGHTS.saturating_sub(visible.len());
                visible.extend(code_blocks_in(row_key(row), &body, palette, remaining));
            }
            index += 1;
        }
        let jobs = self.code_highlights.borrow_mut().plan(&visible);
        for block in jobs {
            let job_palette = SyntaxPalette::from_theme(&theme);
            let job_code = block.code.clone();
            let grammar = block.grammar;
            let completed = block.clone();
            let task = cx.spawn(async move |this, cx| {
                let spans =
                    cx.background_executor()
                        .spawn(async move {
                            code_syntax::highlight_block(grammar, &job_code, &job_palette)
                        })
                        .await;
                this.update(cx, |view, cx| {
                    let stored = view
                        .code_highlights
                        .borrow_mut()
                        .complete(&completed, spans);
                    if stored {
                        cx.notify();
                    }
                })
                .ok();
            });
            self.code_highlights
                .borrow_mut()
                .insert_pending(block, task);
        }
    }
}

#[cfg(test)]
mod tests;
