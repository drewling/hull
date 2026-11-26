use super::{ReadLedger, ReadReceipt, replace_page_to_file, replace_text_to_file};
use crate::project_file_write::ProjectMutationEntryIdentity;
use hull_core::{ContentHash, ProjectId, RunId, SeatId};
use std::io::Read;
use tokio_util::sync::CancellationToken;

fn identity() -> ProjectMutationEntryIdentity {
    ProjectMutationEntryIdentity {
        parent_device: 1,
        parent_inode: 2,
        leaf_name_hex: "66696c65".to_owned(),
    }
}

fn replace_text(source: &str, old: &str, new: &str, replace_all: bool) -> Option<(String, usize)> {
    let (mut output, count) = replace_text_to_file(source, old, new, replace_all).ok()??;
    let mut edited = String::new();
    output.read_to_string(&mut edited).ok()?;
    Some((edited, count))
}

#[test]
fn edit_receipt_survives_intervening_rounds_but_is_scoped_to_run() {
    let project = ProjectId::new();
    let seat = SeatId::new();
    let run = RunId::new();
    let other_run = RunId::new();
    let hash = ContentHash::sha256(b"content");
    let mut ledger = ReadLedger::default();
    ledger.record(
        (project, seat, run, 1, "src/lib.rs".to_owned()),
        ReadReceipt {
            hash: hash.clone(),
            page_range: None,
            identity: identity(),
        },
    );

    ledger.record(
        (project, seat, run, 5, "src/lib.rs".to_owned()),
        ReadReceipt {
            hash: ContentHash::sha256(b"later"),
            page_range: None,
            identity: identity(),
        },
    );
    assert!(
        ledger
            .take_for_edit(project, seat, other_run, 2, "src/lib.rs")
            .is_none()
    );
    assert_eq!(
        ledger.take_for_edit(project, seat, run, 4, "src/lib.rs"),
        Some(ReadReceipt {
            hash,
            page_range: None,
            identity: identity(),
        })
    );
    assert!(
        ledger
            .take_for_edit(project, seat, run, 2, "src/lib.rs")
            .is_none()
    );
}

#[test]
fn edit_requires_a_runtime_read_receipt_for_external_paths() {
    let mut ledger = ReadLedger::default();
    assert!(
        ledger
            .take_for_edit(
                ProjectId::new(),
                SeatId::new(),
                RunId::new(),
                2,
                "src/lib.rs"
            )
            .is_none()
    );
}

#[test]
fn exact_edit_requires_unique_match_unless_replace_all_is_enabled() {
    assert!(replace_text("one one", "one", "two", false).is_none());
    assert_eq!(
        replace_text("one one", "one", "two", true),
        Some(("two two".into(), 2))
    );
}

#[test]
fn edit_falls_back_to_line_endings_and_trailing_whitespace_only() {
    let (edited, matches) = replace_text(
        "alpha  \r\nbeta\r\n",
        "alpha\nbeta\n",
        "gamma\ndelta\n",
        false,
    )
    .unwrap();
    assert_eq!(matches, 1);
    assert_eq!(edited, "gamma\r\ndelta\r\n");
}

#[test]
fn replacement_normalizes_crlf_input_without_duplicating_carriage_returns() {
    let (edited, matches) = replace_text(
        "before\r\nafter\r\n",
        "before",
        "first\r\nsecond\r\n",
        false,
    )
    .unwrap();
    assert_eq!(matches, 1);
    assert_eq!(edited, "first\r\nsecond\r\nafter\r\n");
}

#[test]
fn replacement_uses_the_matched_lines_local_line_ending() {
    let (edited, matches) =
        replace_text("alpha\r\nbeta\ngamma\r\n", "beta\n", "one\ntwo\n", false).unwrap();
    assert_eq!(matches, 1);
    assert_eq!(edited, "alpha\r\none\ntwo\ngamma\r\n");
}

#[test]
fn normalized_ambiguous_edit_is_rejected() {
    assert!(replace_text("x  \ny  \nx\ny", "x\ny", "z", false).is_none());
}

#[test]
fn replacement_output_can_exceed_one_mebibyte() {
    let replacement = "y".repeat(1024 * 1024 + 1);
    let (edited, count) = replace_text("x", "x", &replacement, false).unwrap();

    assert_eq!(count, 1);
    assert_eq!(edited.len(), replacement.len());
    assert!(edited.bytes().all(|byte| byte == b'y'));
}

#[test]
fn page_edit_preserves_replacement_newline_before_untouched_suffix_newline() {
    let directory = tempfile::tempdir().unwrap();
    let source = b"x\nrest";
    std::fs::write(directory.path().join("notes.txt"), source).unwrap();
    let target = crate::project_file_write::resolve_project_mutation_target(
        directory.path(),
        "notes.txt",
        false,
    )
    .unwrap();
    let (mut edited, count) = replace_page_to_file(
        &target,
        None,
        0,
        "x",
        "y\n",
        &ContentHash::sha256(source),
        &CancellationToken::new(),
    )
    .unwrap()
    .unwrap();
    let mut result = String::new();
    edited.read_to_string(&mut result).unwrap();

    assert_eq!(count, 1);
    assert_eq!(result, "y\n\nrest");
}
