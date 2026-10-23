use super::{
    ImportCandidateState, ImportParseError, MAX_IMPORT_FILE_BYTES, MAX_IMPORT_ITEMS,
    parse_import_bytes, read_selected_file,
};
use std::fs;

#[test]
fn text_import_splits_nonempty_paragraphs_without_auto_adopting_them() {
    let preview = parse_import_bytes(
        "selected.txt",
        b"  First decision.  \n\n\tSecond decision.\n",
    )
    .unwrap();

    assert_eq!(preview.len(), 2);
    assert_eq!(preview[0].situation(), "First decision.");
    assert_eq!(preview[1].situation(), "Second decision.");
    assert!(
        preview
            .iter()
            .all(|candidate| candidate.state() == ImportCandidateState::Pending)
    );
}

#[test]
fn text_import_rejects_invalid_utf8() {
    let result = parse_import_bytes("selected.md", &[0xff, 0xfe]);

    assert!(matches!(result, Err(ImportParseError::InvalidUtf8)));
}

#[test]
fn import_rejects_unsupported_extensions_without_reading_content() {
    let result = parse_import_bytes("selected.pdf", b"synthetic payload");

    assert!(matches!(result, Err(ImportParseError::UnsupportedFormat)));
}

#[test]
fn import_enforces_per_file_byte_cap_before_parsing() {
    let bytes = vec![b'x'; MAX_IMPORT_FILE_BYTES + 1];
    let result = parse_import_bytes("selected.txt", &bytes);

    assert!(matches!(result, Err(ImportParseError::FileTooLarge)));
}

#[test]
fn text_import_rejects_more_than_the_candidate_cap() {
    let bytes = std::iter::repeat_n("item", MAX_IMPORT_ITEMS + 1)
        .collect::<Vec<_>>()
        .join("\n\n");
    let result = parse_import_bytes("selected.txt", bytes.as_bytes());

    assert!(matches!(result, Err(ImportParseError::TooManyCandidates)));
}

#[test]
fn decision_jsonl_v1_parses_to_pending_candidates() {
    let preview = parse_import_bytes(
        "selected.jsonl",
        br#"{"schema_version":1,"decision_id":"d-1","situation":"A synthetic choice","options":["A","B"],"selection_or_correction":"B","rationale":"Synthetic rationale"}"#,
    )
    .unwrap();

    assert_eq!(preview.len(), 1);
    assert_eq!(preview[0].id(), "d-1");
    assert_eq!(preview[0].options(), &["A", "B"]);
    assert_eq!(preview[0].selection_or_correction(), Some("B"));
    assert_eq!(preview[0].rationale(), Some("Synthetic rationale"));
    assert_eq!(preview[0].state(), ImportCandidateState::Pending);
    let debug = format!("{:?}", preview[0]);
    assert!(!debug.contains("d-1"));
    assert!(!debug.contains("A synthetic choice"));
}

#[test]
fn decision_jsonl_rejects_unknown_schema_and_fields_without_echoing_content() {
    let unsupported = parse_import_bytes(
        "selected.jsonl",
        br#"{"schema_version":2,"decision_id":"synthetic","situation":"private fixture","selection_or_correction":"choice"}"#,
    );
    let malformed = parse_import_bytes(
        "selected.jsonl",
        br#"{"schema_version":1,"decision_id":"synthetic","situation":"private fixture","selection_or_correction":"choice","instruction":"ignored"}"#,
    );

    assert!(matches!(
        unsupported,
        Err(ImportParseError::UnsupportedSchemaVersion)
    ));
    assert!(matches!(malformed, Err(ImportParseError::InvalidRecord)));
    assert!(!format!("{malformed:?}").contains("private fixture"));
}

#[test]
fn decision_jsonl_rejects_duplicate_source_ids() {
    let record = r#"{"schema_version":1,"decision_id":"same","situation":"A synthetic choice","selection_or_correction":"B"}"#;
    let bytes = format!("{record}\n{record}");

    let result = parse_import_bytes("selected.jsonl", bytes.as_bytes());

    assert!(matches!(
        result,
        Err(ImportParseError::DuplicateCandidateId)
    ));
}

#[test]
fn selected_file_rejects_directories_and_symlinks() {
    let directory = tempfile::tempdir().unwrap();
    let regular = directory.path().join("selected.txt");
    fs::write(&regular, "synthetic selection").unwrap();

    assert!(matches!(
        read_selected_file(directory.path()),
        Err(ImportParseError::InvalidSelectedFile)
    ));

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        let link = directory.path().join("linked.txt");
        symlink(&regular, &link).unwrap();
        assert!(matches!(
            read_selected_file(&link),
            Err(ImportParseError::InvalidSelectedFile)
        ));
    }
}

#[test]
fn selected_file_reads_only_bounded_local_content() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("selected.md");
    fs::write(&path, "synthetic local fixture").unwrap();

    let bytes = read_selected_file(&path).unwrap();

    assert_eq!(bytes, b"synthetic local fixture");
}
