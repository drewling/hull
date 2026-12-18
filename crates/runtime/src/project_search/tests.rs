use super::compile_relative_glob;

#[expect(
    clippy::too_many_arguments,
    reason = "The fixture forwards the search options unchanged."
)]
fn grep_sync(
    root: &std::path::Path,
    path: Option<&str>,
    pattern: &str,
    glob: Option<&str>,
    case_insensitive: bool,
    context: usize,
    mode: &str,
    limit: usize,
) -> Result<String, super::SearchError> {
    super::grep_sync(
        &std::fs::canonicalize(root).unwrap(),
        path,
        pattern,
        glob,
        case_insensitive,
        context,
        mode,
        limit,
        tokio_util::sync::CancellationToken::new(),
    )
}

fn glob_sync(
    root: &std::path::Path,
    path: Option<&str>,
    pattern: &str,
    limit: usize,
) -> Result<String, super::SearchError> {
    super::glob_sync(
        &std::fs::canonicalize(root).unwrap(),
        path,
        pattern,
        limit,
        tokio_util::sync::CancellationToken::new(),
    )
}
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

#[test]
fn grep_respects_ignore_files_binary_and_result_modes() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("visible.rs"), "first\nneedle here\nlast\n").unwrap();
    fs::write(temp.path().join("hidden.txt"), "needle hidden\n").unwrap();
    fs::write(temp.path().join(".agentignore"), "hidden.txt\n").unwrap();
    fs::write(temp.path().join("binary.dat"), b"needle\0hidden").unwrap();
    assert_eq!(
        grep_sync(
            temp.path(),
            None,
            "needle",
            None,
            false,
            0,
            "files_with_matches",
            250
        )
        .unwrap(),
        "visible.rs"
    );
    assert_eq!(
        grep_sync(
            temp.path(),
            Some("."),
            "needle",
            None,
            false,
            0,
            "files_with_matches",
            250,
        )
        .unwrap(),
        "visible.rs"
    );
    assert_eq!(
        grep_sync(
            temp.path(),
            Some(""),
            "needle",
            None,
            false,
            0,
            "files_with_matches",
            250,
        )
        .unwrap(),
        "visible.rs"
    );
    assert_eq!(
        grep_sync(temp.path(), None, "needle", None, false, 1, "content", 250).unwrap(),
        "visible.rs-1-first\nvisible.rs:2:needle here\nvisible.rs-3-last"
    );
    assert_eq!(
        grep_sync(temp.path(), None, "needle", None, false, 0, "count", 250).unwrap(),
        "visible.rs:1"
    );
}

#[test]
fn grep_and_glob_stop_when_scan_cancellation_is_requested() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("needle.txt"), "needle").unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    let cancellation = tokio_util::sync::CancellationToken::new();
    cancellation.cancel();

    assert!(
        super::grep_sync(
            &root,
            None,
            "needle",
            None,
            false,
            0,
            "files_with_matches",
            250,
            cancellation.clone(),
        )
        .is_err()
    );
    assert!(super::glob_sync(&root, None, "*.txt", 250, cancellation).is_err());
}

#[test]
fn grep_searches_large_files_in_every_output_mode() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("large.txt");
    let lines = 1_500_000;
    let mut contents = b"x\n".repeat(lines);
    contents.extend_from_slice(b"needle\n");
    fs::write(path, contents).unwrap();

    assert_eq!(
        grep_sync(
            temp.path(),
            None,
            "needle",
            None,
            false,
            0,
            "files_with_matches",
            250,
        )
        .unwrap(),
        "large.txt"
    );
    assert_eq!(
        grep_sync(temp.path(), None, "needle", None, false, 0, "count", 250).unwrap(),
        "large.txt:1"
    );
    assert_eq!(
        grep_sync(temp.path(), None, "needle", None, false, 0, "content", 250).unwrap(),
        format!("large.txt:{}:needle", lines + 1)
    );
}

#[test]
fn grep_reports_an_incomplete_scan_for_a_line_over_the_memory_limit() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(
        temp.path().join("long.txt"),
        "x".repeat(crate::MAX_PROJECT_FILE_BYTES + 1),
    )
    .unwrap();

    let output = grep_sync(temp.path(), None, "needle", None, false, 0, "content", 250).unwrap();

    assert!(output.contains("Search incomplete"), "got: {output}");
    assert!(output.contains("matches may be missing"), "got: {output}");
}

#[test]
fn cancellation_interrupts_a_single_file_read() {
    struct CancellingReader(tokio_util::sync::CancellationToken);

    impl std::io::Read for CancellingReader {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            self.0.cancel();
            buffer[0] = b'x';
            Ok(1)
        }
    }

    let cancellation = tokio_util::sync::CancellationToken::new();
    let mut reader = super::CancellableReader {
        file: CancellingReader(cancellation.clone()),
        cancellation: &cancellation,
    };
    assert_eq!(std::io::Read::read(&mut reader, &mut [0]).unwrap(), 1);
    let error = std::io::Read::read(&mut reader, &mut [0]).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::Other);
}

#[cfg(unix)]
#[test]
fn grep_discloses_unreadable_files_instead_of_reporting_no_matches() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("unreadable.txt");
    fs::write(&path, "needle\n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o0)).unwrap();

    let output = grep_sync(
        temp.path(),
        None,
        "needle",
        None,
        false,
        0,
        "files_with_matches",
        250,
    )
    .unwrap();

    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(output.contains("Search incomplete"), "got: {output}");
    assert!(output.contains("matches may be missing"), "got: {output}");
    assert_ne!(output, "No matches.");
}

#[test]
fn list_grep_and_glob_disclose_scan_budget_exhaustion() {
    let temp = tempfile::tempdir().unwrap();
    let entries = crate::filesystem_scan::max_scan_entries() + 64;
    for index in 0..entries {
        fs::write(
            temp.path().join(format!("entry-{index:05}.txt")),
            "needle\n",
        )
        .unwrap();
    }

    crate::project_list_dir::tests::assert_budget_exhaustion(temp.path(), entries);
    let grep = grep_sync(
        temp.path(),
        None,
        "needle",
        None,
        false,
        0,
        "files_with_matches",
        entries,
    )
    .unwrap();
    let glob = glob_sync(temp.path(), None, "*.txt", entries).unwrap();

    assert!(
        grep.contains("incomplete: scan budget reached"),
        "got: {grep}"
    );
    assert!(
        glob.contains("incomplete: scan budget reached"),
        "got: {glob}"
    );
    assert!(grep.lines().count() < entries);
    assert!(glob.lines().count() < entries);
}

#[test]
fn glob_patterns_reject_parent_components_and_absolute_paths() {
    assert!(compile_relative_glob("../secret").is_err());
    assert!(compile_relative_glob("src/../../secret").is_err());
    assert!(compile_relative_glob("/etc/passwd").is_err());
}

#[tokio::test]
async fn search_reports_the_argument_that_needs_fixing() {
    let temp = tempfile::tempdir().unwrap();
    for (pattern, glob, path, expected) in [
        ("[", None, None, "`pattern`"),
        ("text", Some("../*"), None, "`glob`"),
        ("text", None, Some("missing"), "`path`"),
    ] {
        let root = temp.path().to_owned();
        let outcome = super::run_scan(
            tokio_util::sync::CancellationToken::new(),
            move |_| grep_sync(&root, path, pattern, glob, false, 0, "content", 1),
            "search_failed",
            "project search could not be completed",
        )
        .await;
        let hull_core::ToolOutcome::Error { message, .. } = outcome else {
            panic!("expected error");
        };
        assert!(message.contains(expected), "got: {message}");
    }
}

#[test]
fn grep_accepts_path_like_regular_expressions() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("routes.txt"), "/api/users\n../parent\n").unwrap();
    assert_eq!(
        grep_sync(
            temp.path(),
            None,
            r"/api/users|\.\./parent",
            None,
            false,
            0,
            "content",
            250,
        )
        .unwrap(),
        "routes.txt:1:/api/users\nroutes.txt:2:../parent"
    );
}

#[test]
fn searches_outside_the_working_folder_return_an_absolute_path() {
    let temp = tempfile::tempdir().unwrap();
    let working = temp.path().join("working");
    let sibling = temp.path().join("sibling");
    fs::create_dir(&working).unwrap();
    fs::create_dir(&sibling).unwrap();
    fs::write(working.join("same.txt"), "wrong copy").unwrap();
    fs::write(sibling.join("same.txt"), "needle").unwrap();

    let expected = fs::canonicalize(sibling.join("same.txt"))
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/");
    assert_eq!(
        grep_sync(
            &working,
            Some("../sibling"),
            "needle",
            None,
            false,
            0,
            "files_with_matches",
            250,
        )
        .unwrap(),
        expected
    );
    assert_eq!(
        glob_sync(&working, sibling.to_str(), "*.txt", 250).unwrap(),
        expected
    );
}

#[test]
fn grep_shows_the_match_in_a_line_longer_than_the_display_limit() {
    let temp = tempfile::tempdir().unwrap();
    let line = format!("{}needle{}", "界".repeat(700), "b".repeat(700));
    fs::write(
        temp.path().join("min.js"),
        format!("{line}\nshort needle\n"),
    )
    .unwrap();
    let out = grep_sync(temp.path(), None, "needle", None, false, 0, "content", 250).unwrap();
    let first = out.lines().next().unwrap();
    assert!(first.starts_with("min.js:1:…"), "{first}");
    assert!(first.contains("needle") && first.ends_with('…'), "{first}");
    assert!(out.ends_with("min.js:2:short needle"), "{out}");
}

#[test]
fn grep_context_overlap_is_shown_once_in_order() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("f.txt"), "a\nneedle\nb\nneedle\nc\n").unwrap();
    let out = grep_sync(temp.path(), None, "needle", None, false, 1, "content", 250).unwrap();
    assert_eq!(
        out,
        "f.txt-1-a\nf.txt:2:needle\nf.txt-3-b\nf.txt:4:needle\nf.txt-5-c"
    );
}

#[test]
fn tiny_content_limit_still_counts_every_omitted_line() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("many"), "x\n".repeat(500_000)).unwrap();
    let out = grep_sync(temp.path(), None, "x", None, false, 1, "content", 1).unwrap();
    assert_eq!(out, "many:1:x\n[499999 results omitted]");
}
