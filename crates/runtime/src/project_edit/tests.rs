use super::{ReadLedger, ReadReceipt, find_matches, replace_text_to_file};
use crate::project_file_write::ProjectMutationEntryIdentity;
use hull_core::{ContentHash, ProjectId, RunId, SeatId, ToolCallId};
use std::io::{Read, Write};
use tokio_util::sync::CancellationToken;

fn identity() -> ProjectMutationEntryIdentity {
    ProjectMutationEntryIdentity {
        parent_device: 1,
        parent_inode: 2,
        leaf_name_hex: "66696c65".to_owned(),
    }
}

fn replace_text(source: &str, old: &str, new: &str, replace_all: bool) -> Option<(String, usize)> {
    let (mut output, count) = replace_text_to_file(source, old, new, replace_all)
        .ok()?
        .ok()?;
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
        (project, seat, run, 1, None, "src/lib.rs".to_owned()),
        ReadReceipt {
            hash: hash.clone(),
            page_range: None,
            identity: identity(),
            usable_in_same_round: false,
        },
    );

    ledger.record(
        (project, seat, run, 5, None, "src/lib.rs".to_owned()),
        ReadReceipt {
            hash: ContentHash::sha256(b"later"),
            page_range: None,
            identity: identity(),
            usable_in_same_round: false,
        },
    );
    assert!(
        ledger
            .receipt_for_edit(project, seat, other_run, 2, None, "src/lib.rs")
            .is_err()
    );
    assert_eq!(
        ledger.receipt_for_edit(project, seat, run, 4, None, "src/lib.rs"),
        Ok(ReadReceipt {
            hash,
            page_range: None,
            identity: identity(),
            usable_in_same_round: false,
        })
    );
    // A receipt stays until a success, a changed file or a new read replaces it.
    assert!(
        ledger
            .receipt_for_edit(project, seat, run, 2, None, "src/lib.rs")
            .is_ok()
    );
}

#[test]
fn installed_receipt_can_feed_a_later_sibling_but_a_read_cannot() {
    let project = ProjectId::new();
    let seat = SeatId::new();
    let run = RunId::new();
    let mut ledger = ReadLedger::default();
    let key = (project, seat, run, 2, None, "notes.txt".to_owned());
    ledger.record(
        key.clone(),
        ReadReceipt {
            hash: ContentHash::sha256(b"before"),
            page_range: None,
            identity: identity(),
            usable_in_same_round: false,
        },
    );
    assert!(
        ledger
            .receipt_for_edit(project, seat, run, 2, None, "notes.txt")
            .is_err()
    );
    ledger.record(
        key,
        ReadReceipt {
            hash: ContentHash::sha256(b"after"),
            page_range: None,
            identity: identity(),
            usable_in_same_round: true,
        },
    );
    assert!(
        ledger
            .receipt_for_edit(project, seat, run, 2, None, "notes.txt")
            .is_ok()
    );
}

#[test]
fn same_round_read_is_limited_to_its_code_mode_script() {
    let project = ProjectId::new();
    let seat = SeatId::new();
    let run = RunId::new();
    let first_script = ToolCallId::new();
    let mut ledger = ReadLedger::default();
    ledger.record(
        (
            project,
            seat,
            run,
            2,
            Some(first_script),
            "notes.txt".to_owned(),
        ),
        ReadReceipt {
            hash: ContentHash::sha256(b"before"),
            page_range: None,
            identity: identity(),
            usable_in_same_round: true,
        },
    );
    assert!(
        ledger
            .receipt_for_edit(project, seat, run, 2, Some(first_script), "notes.txt")
            .is_ok()
    );
    assert!(
        ledger
            .receipt_for_edit(project, seat, run, 2, Some(ToolCallId::new()), "notes.txt")
            .is_err()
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
fn matches_are_found_when_they_overlap_or_span_two_reads() {
    let mut source = tempfile::tempfile().unwrap();
    let padding = 64 * 1024 - 1;
    source.write_all(&vec![b'.'; padding]).unwrap();
    source.write_all(b"aaa").unwrap();

    let end = padding as u64 + 3;
    assert_eq!(
        find_matches(&mut source, &(0..end), "aa", 5, &CancellationToken::new()).unwrap(),
        [end - 3, end - 2]
    );
}
