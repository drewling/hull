//! Syntax colour and line numbers for transcript code blocks.
//!
//! Grammars come from gpui-component's tree-sitter features (Rust, Bash and JSON are enabled).
//! Any other fence language falls back to plain text: no colour is invented for it.

#[cfg(test)]
mod tests;

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::ops::Range;

use gpui::{HighlightStyle, Hsla};
use gpui_component::{Rope, highlighter::SyntaxHighlighter, input::HighlightStyleResolver};

use crate::theme::Theme;

/// Maps a fence language to the grammar name gpui-component knows, or `None` for plain text.
pub(super) fn grammar_name(language: &str) -> Option<&'static str> {
    match language.trim().to_ascii_lowercase().as_str() {
        "rust" | "rs" => Some("rust"),
        "bash" | "sh" | "shell" | "zsh" => Some("bash"),
        "json" => Some("json"),
        _ => None,
    }
}

/// Colours for syntax captures, taken from Hull's theme tokens rather than gpui-component's palette.
pub(super) struct SyntaxPalette {
    keyword: Hsla,
    string: Hsla,
    comment: Hsla,
    number: Hsla,
    function: Hsla,
}

impl SyntaxPalette {
    pub(super) fn from_theme(theme: &Theme) -> Self {
        Self {
            keyword: theme.accent.into(),
            string: theme.status_running.into(),
            comment: theme.text_faint.into(),
            number: theme.status_waiting.into(),
            function: theme.text.into(),
        }
    }
}

impl HighlightStyleResolver for SyntaxPalette {
    fn style(&self, name: &str) -> Option<HighlightStyle> {
        let color = match name {
            "keyword" | "keyword.control" | "keyword.function" | "keyword.operator" => self.keyword,
            "string" | "string.special" => self.string,
            "comment" => self.comment,
            "number" | "constant" | "constant.builtin" | "boolean" => self.number,
            "function" | "function.method" | "function.builtin" => self.function,
            _ => return None,
        };
        Some(HighlightStyle::color(color))
    }
}

/// Largest block that is highlighted at all; bigger blocks stay plain text.
// why: each admitted job and each retained entry holds the block's text, so the size is capped
// (review of #3622: unbounded retained work).
pub(super) const MAX_HIGHLIGHT_BYTES: usize = 16 * 1024;

pub(super) type Spans = Vec<(Range<usize>, HighlightStyle)>;

/// Parses `code` with `grammar` and returns colour spans. Runs on a background thread, so it builds
/// its own highlighter; the UI thread never parses. `SyntaxPalette` holds only `Hsla`, which is `Send`.
pub(super) fn highlight_block(grammar: &'static str, code: &str, palette: &SyntaxPalette) -> Spans {
    let rope = Rope::from(code);
    let mut highlighter = SyntaxHighlighter::new(grammar);
    highlighter.update(None, &rope, None);
    highlighter.styles(&(0..code.len()), palette)
}

/// Finds, for each piece in ascending order, the first range in list order that contains it.
/// Ranges are added by start and removed once they end, so each piece costs O(log n) amortised.
struct Covering<'a> {
    by_start: Vec<usize>,
    next: usize,
    active: BinaryHeap<Reverse<(usize, usize)>>,
    ranges: &'a [(Range<usize>, HighlightStyle)],
}

impl<'a> Covering<'a> {
    fn new(ranges: &'a [(Range<usize>, HighlightStyle)]) -> Self {
        let mut by_start: Vec<usize> = (0..ranges.len()).collect();
        by_start.sort_by_key(|&index| ranges.get(index).map(|(range, _)| range.start));
        Self {
            by_start,
            next: 0,
            active: BinaryHeap::new(),
            ranges,
        }
    }

    /// Boundaries are edges of every range, so a range that has not ended before `piece.start`
    /// contains the whole piece.
    fn first_containing(&mut self, piece: &Range<usize>) -> Option<&'a HighlightStyle> {
        while let Some(&index) = self.by_start.get(self.next) {
            let Some((range, _)) = self.ranges.get(index) else {
                break;
            };
            if range.start > piece.start {
                break;
            }
            self.active.push(Reverse((index, range.end)));
            self.next += 1;
        }
        while let Some(Reverse((_, end))) = self.active.peek() {
            if *end > piece.start {
                break;
            }
            self.active.pop();
        }
        let Reverse((index, _)) = self.active.peek()?;
        self.ranges.get(*index).map(|(_, style)| style)
    }
}

/// Lays colour spans and search spans over one text run. Where they overlap, the search span wins.
/// The result is sorted and non-overlapping, as GPUI's text runs require.
pub(super) fn merge_spans(
    syntax: &[(Range<usize>, HighlightStyle)],
    search: &[(Range<usize>, HighlightStyle)],
) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut edges: Vec<usize> = syntax
        .iter()
        .chain(search)
        .flat_map(|(range, _)| [range.start, range.end])
        .collect();
    edges.sort_unstable();
    edges.dedup();
    let mut search_cover = Covering::new(search);
    let mut syntax_cover = Covering::new(syntax);
    let mut merged: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    for bounds in edges.windows(2) {
        let &[start, end] = bounds else { continue };
        let piece = start..end;
        let style = search_cover
            .first_containing(&piece)
            .or_else(|| syntax_cover.first_containing(&piece))
            .copied();
        let Some(style) = style else { continue };
        match merged.last_mut() {
            Some((last, last_style)) if last.end == piece.start && *last_style == style => {
                last.end = piece.end;
            }
            _ => merged.push((piece, style)),
        }
    }
    merged
}

/// One number per line, right-aligned by the caller, so the gutter shares the code's line heights.
pub(super) fn line_numbers(code: &str) -> String {
    let lines = code.split('\n').count().max(1);
    (1..=lines)
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}
