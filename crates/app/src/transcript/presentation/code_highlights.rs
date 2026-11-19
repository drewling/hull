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

#[derive(Clone)]
pub(in crate::transcript) struct CodeBlock {
    key: CodeBlockKey,
    code: String,
    grammar: &'static str,
}

/// Highlight state for the visible code blocks. The view owns it; render reads it.
#[derive(Default)]
pub(in crate::transcript) struct CodeHighlights {
    entries: HashMap<CodeBlockKey, Entry>,
}

struct Entry {
    code: String,
    state: EntryState,
}

enum EntryState {
    Pending(Task<()>),
    Ready(Spans),
}

impl CodeHighlights {
    /// Colour spans for a block, only when its job has finished for exactly this text.
    pub(in crate::transcript) fn spans_for(&self, key: CodeBlockKey, code: &str) -> Option<&Spans> {
        let entry = self.entries.get(&key)?;
        match &entry.state {
            EntryState::Ready(spans) if entry.code == code => Some(spans),
            _ => None,
        }
    }

    /// Keeps the entries of blocks that are still visible with unchanged text, drops the rest (which
    /// cancels their queued jobs), and returns the visible blocks that still need a job.
    fn plan(&mut self, visible: &[CodeBlock]) -> Vec<CodeBlock> {
        let visible = visible
            .get(..visible.len().min(MAX_CODE_HIGHLIGHTS))
            .unwrap_or(visible);
        self.entries.retain(|key, entry| {
            visible
                .iter()
                .any(|block| block.key == *key && block.code == entry.code)
        });
        visible
            .iter()
            .filter(|block| !self.entries.contains_key(&block.key))
            .cloned()
            .collect()
    }

    fn insert_pending(&mut self, key: CodeBlockKey, code: String, task: Task<()>) {
        self.entries.insert(
            key,
            Entry {
                code,
                state: EntryState::Pending(task),
            },
        );
    }

    /// Stores a finished job's spans when the block still awaits a job for exactly this text. A
    /// stale result returns `false` and changes nothing.
    fn complete(&mut self, key: CodeBlockKey, code: &str, spans: Spans) -> bool {
        let Some(entry) = self.entries.get_mut(&key) else {
            return false;
        };
        if entry.code != code || !matches!(entry.state, EntryState::Pending(_)) {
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

/// The highlightable code blocks in one row, numbered as render numbers them.
fn code_blocks_of_row(row: &TranscriptRow) -> Vec<CodeBlock> {
    let Some((_, body)) = transcript_display_message(row.message()) else {
        return Vec::new();
    };
    let run = row.run;
    let message = match &row.kind {
        TranscriptRowKind::Prompt { task, index, .. } => TranscriptMessageKey::Prompt {
            run,
            task: *task,
            index: *index,
        },
        TranscriptRowKind::Block(block) => TranscriptMessageKey::Block {
            run,
            sequence: block.sequence,
        },
    };
    let mut blocks = Vec::new();
    let mut code_index = 0;
    for segment in transcript_segments(&body) {
        let TranscriptSegment::Code { text, language } = segment else {
            continue;
        };
        let index = code_index;
        code_index += 1;
        if text.len() > MAX_HIGHLIGHT_BYTES {
            continue;
        }
        let grammar = language.as_deref().and_then(code_syntax::grammar_name);
        if let Some(grammar) = grammar {
            blocks.push(CodeBlock {
                key: (message, index),
                code: text,
                grammar,
            });
        }
    }
    blocks
}

impl TranscriptView {
    /// Admits the code blocks in the visible rows, starts their jobs and drops the other entries.
    /// The walk starts at the list's scroll top and stops at the first row not visible, so work is
    /// bounded by the viewport rather than by the loaded history.
    pub(super) fn update_code_highlights(&mut self, cx: &mut Context<Self>) {
        let mut visible = Vec::new();
        let mut index = self.list.logical_scroll_top().item_ix;
        while visible.len() < MAX_CODE_HIGHLIGHTS {
            if self.list.item_is_below_viewport(index) != Some(false) {
                break;
            }
            let Some(row) = self.rows.get(index) else {
                break;
            };
            visible.extend(code_blocks_of_row(row));
            index += 1;
        }
        let jobs = self.code_highlights.borrow_mut().plan(&visible);
        let theme = cx.hull_theme();
        for block in jobs {
            let palette = SyntaxPalette::from_theme(&theme);
            let job_code = block.code.clone();
            let check_code = block.code.clone();
            let (key, grammar) = (block.key, block.grammar);
            let task = cx.spawn(async move |this, cx| {
                let spans = cx
                    .background_executor()
                    .spawn(
                        async move { code_syntax::highlight_block(grammar, &job_code, &palette) },
                    )
                    .await;
                this.update(cx, |view, cx| {
                    let stored =
                        view.code_highlights
                            .borrow_mut()
                            .complete(key, &check_code, spans);
                    if stored {
                        cx.notify();
                    }
                })
                .ok();
            });
            self.code_highlights
                .borrow_mut()
                .insert_pending(block.key, block.code, task);
        }
    }
}

#[cfg(test)]
mod tests;
