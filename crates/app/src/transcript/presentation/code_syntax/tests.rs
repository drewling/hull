use gpui::{HighlightStyle, WindowAppearance};

use super::{
    MAX_HIGHLIGHT_BYTES, SyntaxPalette, grammar_name, gutter_numbers, highlight_block,
    line_numbers, merge_spans,
};
use crate::theme::Theme;

fn palette() -> SyntaxPalette {
    SyntaxPalette::from_theme(&Theme::for_appearance(WindowAppearance::Light, false))
}

fn style(index: u8) -> HighlightStyle {
    HighlightStyle {
        font_weight: Some(gpui::FontWeight(f32::from(index))),
        ..Default::default()
    }
}

#[test]
fn only_the_bundled_grammars_are_coloured_and_aliases_resolve() {
    assert_eq!(grammar_name("Rust"), Some("rust"));
    assert_eq!(grammar_name("rs"), Some("rust"));
    assert_eq!(grammar_name("sh"), Some("bash"));
    assert_eq!(grammar_name("json"), Some("json"));
    assert_eq!(grammar_name("python"), None);
    assert_eq!(grammar_name("Code"), None);
}

#[test]
fn rust_keywords_receive_a_colour_span() {
    let spans = highlight_block("rust", "fn main() {}", &palette());
    assert!(
        spans
            .iter()
            .any(|(range, _)| range.start == 0 && range.end == 2),
        "the `fn` keyword should be coloured, got {spans:?}"
    );
}

#[test]
fn line_numbers_count_every_line_including_a_trailing_one() {
    assert_eq!(line_numbers("a\nb\nc"), "1\n2\n3");
    assert_eq!(line_numbers(""), "1");
}

#[test]
fn search_spans_win_where_they_overlap_syntax_spans() {
    let syntax = [(0..6, style(1))];
    let search = [(2..4, style(2))];
    let merged = merge_spans(&syntax, &search);
    assert_eq!(
        merged,
        vec![(0..2, style(1)), (2..4, style(2)), (4..6, style(1))]
    );
}

#[test]
fn merged_spans_are_sorted_and_do_not_overlap() {
    let syntax = [(0..3, style(1)), (5..9, style(1))];
    let search = [(1..6, style(2))];
    let merged = merge_spans(&syntax, &search);
    for pair in merged.windows(2) {
        assert!(pair[0].0.end <= pair[1].0.start, "overlap in {merged:?}");
    }
    assert_eq!(merged.first().map(|(range, _)| range.start), Some(0));
}

#[test]
fn adjacent_equal_spans_coalesce() {
    let syntax = [(0..2, style(1)), (2..4, style(1))];
    assert_eq!(merge_spans(&syntax, &[]), vec![(0..4, style(1))]);
}

#[test]
fn the_earlier_of_two_overlapping_search_spans_wins_each_piece() {
    let search = [(0..6, style(2)), (2..8, style(3))];
    assert_eq!(
        merge_spans(&[], &search),
        vec![(0..6, style(2)), (6..8, style(3))]
    );
}

#[test]
fn many_token_spans_merge_without_losing_any_colour() {
    let syntax: Vec<_> = (0..4000).map(|i| (i * 2..i * 2 + 1, style(1))).collect();
    let search = [(1000..1002, style(2))];
    let merged = merge_spans(&syntax, &search);
    assert_eq!(merged.len(), 4000 + 1 - 1);
    assert!(
        merged
            .iter()
            .any(|(range, s)| *range == (1000..1002) && *s == style(2))
    );
}

#[test]
fn a_block_over_the_byte_cap_shows_no_gutter() {
    let small = "a\nb";
    let large = "x\n".repeat(MAX_HIGHLIGHT_BYTES);
    assert_eq!(gutter_numbers(small).as_deref(), Some("1\n2"));
    assert!(
        gutter_numbers(&large).is_none(),
        "an oversized block builds no per-line gutter"
    );
}
