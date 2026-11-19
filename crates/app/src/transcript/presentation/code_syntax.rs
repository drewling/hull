//! Syntax colour and line numbers for transcript code blocks.
//!
//! Grammars come from gpui-component's tree-sitter features (Rust, Bash and JSON are enabled).
//! Any other fence language falls back to plain text: no colour is invented for it.

#[cfg(test)]
mod tests;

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

/// Parses `code` with `grammar` and returns colour spans. Unknown or disabled grammars return
/// nothing, which leaves the text plain.
pub(super) fn syntax_spans(
    grammar: Option<&str>,
    code: &str,
    palette: &SyntaxPalette,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let Some(grammar) = grammar else {
        return Vec::new();
    };
    let mut highlighter = SyntaxHighlighter::new(grammar);
    highlighter.update(None, &Rope::from(code), None);
    highlighter.styles(&(0..code.len()), palette)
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
    let mut merged: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    for bounds in edges.windows(2) {
        let &[start, end] = bounds else { continue };
        let piece = start..end;
        let style = search
            .iter()
            .find(|(range, _)| range.start <= piece.start && piece.end <= range.end)
            .or_else(|| {
                syntax
                    .iter()
                    .find(|(range, _)| range.start <= piece.start && piece.end <= range.end)
            })
            .map(|(_, style)| *style);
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
