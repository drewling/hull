use super::replace_text;

#[test]
fn exact_match_takes_precedence_over_normalized_alternatives() {
    assert_eq!(
        replace_text("x  \ny\nx\ny", "x\ny", "z", false),
        Some(("x  \ny\nz".into(), 1))
    );
}

#[test]
fn ambiguous_matches_are_rejected_unless_replace_all_is_explicit() {
    assert!(replace_text("one one", "one", "two", false).is_none());
    assert!(replace_text("aaa", "aa", "b", false).is_none());
    assert_eq!(
        replace_text("one one", "one", "two", true),
        Some(("two two".into(), 2))
    );
    assert!(replace_text("x  \ny\nx \ny", "x\ny", "z", false).is_none());
}

#[test]
fn normalized_fallback_preserves_untouched_unicode_and_whitespace() {
    assert_eq!(
        replace_text(
            "前\r\nalpha  \r\nbeta\r\n後  ",
            "alpha\nbeta\n",
            "gamma\ndelta\n",
            false
        ),
        Some(("前\r\ngamma\r\ndelta\r\n後  ".into(), 1))
    );
}

#[test]
fn replacement_uses_dominant_line_endings_without_removing_suffix_newlines() {
    assert_eq!(
        replace_text("alpha\r\nbeta\ngamma\r\n", "beta\n", "one\ntwo\n", false),
        Some(("alpha\r\none\r\ntwo\r\ngamma\r\n".into(), 1))
    );
    assert_eq!(
        replace_text("x\nrest", "x", "y\n", false),
        Some(("y\n\nrest".into(), 1))
    );
    assert_eq!(
        replace_text("x\r\ny\r\n", "x", "a\r\nb\r\n", false),
        Some(("a\r\nb\r\n\r\ny\r\n".into(), 1))
    );
}
