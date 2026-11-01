use super::{
    ImportParseError, parse_import_bytes, read_selected_file,
};
use std::fs;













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










