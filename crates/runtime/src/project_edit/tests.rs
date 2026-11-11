use super::streaming::{EditRequest, stage};
use hull_core::{ContentHash, ProjectRelativePath, ToolOutcome};
use std::io::Read;
use tokio_util::sync::CancellationToken;

fn replace_text(source: &str, old: &str, new: &str, replace_all: bool) -> Option<(String, usize)> {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("source.txt"), source).unwrap();
    let request = EditRequest {
        expected_hash: ContentHash::sha256(source.as_bytes()),
        old: old.into(),
        new: new.into(),
        replace_all,
    };
    match stage(
        root.path(),
        &ProjectRelativePath::new("source.txt").unwrap(),
        &request,
        &CancellationToken::new(),
    ) {
        Ok((mut file, count)) => {
            let mut text = String::new();
            file.read_to_string(&mut text).unwrap();
            Some((text, count))
        }
        Err(outcome) => {
            assert!(
                matches!(outcome, ToolOutcome::Error { code, .. } if code == "edit_match_failed")
            );
            None
        }
    }
}

#[test]
fn exact_matches_reject_additional_normalized_alternatives() {
    for replace_all in [false, true] {
        assert!(replace_text("x  \ny\nx\ny", "x\ny", "z", replace_all).is_none());
    }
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

#[test]
fn streaming_edits_match_across_buffer_boundaries_without_a_line_size_limit() {
    let prefix = "x".repeat(8191);
    let source = format!("{prefix}前\r\nalpha  \r\nbeta\r\n後  ");
    assert_eq!(
        replace_text(&source, "x前", "edge", false),
        Some((
            format!("{}edge\r\nalpha  \r\nbeta\r\n後  ", "x".repeat(8190)),
            1
        ))
    );
    assert_eq!(
        replace_text(&source, "alpha\nbeta\n", "gamma\ndelta\n", false),
        Some((format!("{prefix}前\r\ngamma\r\ndelta\r\n後  "), 1))
    );
    assert_eq!(
        replace_text("aaab", "aab", "z", false),
        Some(("az".into(), 1))
    );
    assert_eq!(
        replace_text("aaaa", "aa", "b", true),
        Some(("bb".into(), 2))
    );
}

#[test]
fn normalized_edits_preserve_long_internal_whitespace_and_skip_long_trailing_whitespace() {
    let whitespace = " \t".repeat(40_000);
    let source = format!("前{whitespace}inside\r\nalpha{whitespace}\r\nbeta\r\n後{whitespace}");
    assert_eq!(
        replace_text(&source, "alpha\nbeta\n", "done\n", false),
        Some((format!("前{whitespace}inside\r\ndone\r\n後{whitespace}"), 1))
    );
    assert_eq!(
        replace_text("x\r\n\r\ny\rz  \nend", "x\n\ny\nz\n", "done\n", false),
        Some(("done\r\nend".into(), 1))
    );
}
