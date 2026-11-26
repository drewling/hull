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
) -> Result<String, ()> {
    super::grep_sync(
        &std::fs::canonicalize(root).unwrap(),
        path,
        pattern,
        glob,
        case_insensitive,
        context,
        mode,
        limit,
        false,
        tokio_util::sync::CancellationToken::new(),
    )
}

fn glob_sync(
    root: &std::path::Path,
    path: Option<&str>,
    pattern: &str,
    limit: usize,
) -> Result<String, ()> {
    super::glob_sync(
        &std::fs::canonicalize(root).unwrap(),
        path,
        pattern,
        limit,
        false,
        tokio_util::sync::CancellationToken::new(),
    )
}
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

#[test]
fn limited_search_skips_escaping_symlinks_but_follows_internal_links() {
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("inside")).unwrap();
    fs::write(root.path().join("inside/inside.txt"), "needle inside").unwrap();
    fs::write(outside.path().join("secret.txt"), "needle secret").unwrap();
    symlink(root.path().join("inside"), root.path().join("internal")).unwrap();
    symlink(outside.path(), root.path().join("escape")).unwrap();
    let root = fs::canonicalize(root.path()).unwrap();
    let token = tokio_util::sync::CancellationToken::new();
    let grep = super::grep_sync(
        &root,
        None,
        "needle",
        None,
        false,
        0,
        "content",
        250,
        true,
        token.clone(),
    )
    .unwrap();
    let glob = super::glob_sync(&root, None, "*.txt", 250, true, token).unwrap();
    assert!(grep.contains("internal/inside.txt"));
    assert!(glob.contains("internal/inside.txt"));
    assert!(!grep.contains("secret") && !grep.contains("escape"));
    assert!(!glob.contains("secret") && !glob.contains("escape"));
}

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
            false,
            cancellation.clone(),
        )
        .is_err()
    );
    assert!(super::glob_sync(&root, None, "*.txt", 250, false, cancellation).is_err());
}

#[test]
fn grep_discloses_oversized_file_instead_of_reporting_no_matches() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("oversized.txt");
    let mut contents = vec![b'x'; crate::MAX_PROJECT_FILE_BYTES + 1];
    contents.extend_from_slice(b"\nneedle\n");
    fs::write(path, contents).unwrap();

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

    assert!(output.contains("oversized.txt"), "got: {output}");
    assert!(output.contains("matches may be missing"), "got: {output}");
    assert_ne!(output, "No matches.");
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
fn grep_counts_matches_past_the_former_per_file_limit() {
    let temp = tempfile::tempdir().unwrap();
    let contents = (0..10_001).map(|_| "needle").collect::<Vec<_>>().join("\n");
    fs::write(temp.path().join("many-lines.txt"), contents).unwrap();

    let output = grep_sync(temp.path(), None, "needle", None, false, 0, "count", 250).unwrap();

    assert_eq!(output, "many-lines.txt:10001");
}

#[test]
fn project_search_and_glob_disclose_scan_budget_exhaustion() {
    let temp = tempfile::tempdir().unwrap();
    let entries = crate::filesystem_scan::max_scan_entries() + 64;
    for index in 0..entries {
        fs::write(
            temp.path().join(format!("entry-{index:05}.txt")),
            "needle\n",
        )
        .unwrap();
    }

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

#[cfg(unix)]
#[test]
fn glob_discloses_unreadable_subdirectories_instead_of_appearing_complete() {
    let temp = tempfile::tempdir().unwrap();
    let blocked = temp.path().join("blocked");
    fs::create_dir(&blocked).unwrap();
    fs::write(temp.path().join("visible.txt"), "visible").unwrap();
    fs::write(blocked.join("hidden.txt"), "hidden").unwrap();
    fs::set_permissions(&blocked, fs::Permissions::from_mode(0o000)).unwrap();

    let output = glob_sync(temp.path(), None, "*.txt", 250).unwrap();

    fs::set_permissions(&blocked, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(output.contains("visible.txt"), "got: {output}");
    assert!(!output.contains("hidden.txt"), "got: {output}");
    assert!(output.contains("Glob incomplete"), "got: {output}");
    assert!(
        output.contains("matches or ordering may be incomplete"),
        "got: {output}"
    );
}

#[test]
fn glob_orders_project_files_newest_first() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir(temp.path().join("src")).unwrap();
    fs::write(temp.path().join("src/a.rs"), "a").unwrap();
    fs::write(temp.path().join("src/b.rs"), "b").unwrap();
    let output = glob_sync(temp.path(), None, "*.rs", 250).unwrap();
    assert_eq!(
        glob_sync(temp.path(), Some("."), "*.rs", 250).unwrap(),
        output
    );
    assert_eq!(
        glob_sync(temp.path(), Some(""), "*.rs", 250).unwrap(),
        output
    );
    assert!(output.lines().all(|line| line.starts_with("src/")));
    assert_eq!(output.lines().count(), 2);
}

#[cfg(unix)]
#[test]
fn search_tools_follow_symlinks_and_accept_parent_and_absolute_paths() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    let sibling = scratch.path().join("sibling");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&sibling).unwrap();
    fs::write(sibling.join("needle.txt"), "needle").unwrap();
    std::os::unix::fs::symlink(&sibling, root.join("linked")).unwrap();

    for path in ["../sibling", sibling.to_str().unwrap(), "linked"] {
        let grep = grep_sync(
            &root,
            Some(path),
            "needle",
            None,
            false,
            0,
            "files_with_matches",
            250,
        )
        .unwrap();
        let glob = glob_sync(&root, Some(path), "*.txt", 250).unwrap();
        assert!(grep.contains("needle.txt"), "{path}: {grep}");
        assert!(glob.contains("needle.txt"), "{path}: {glob}");
    }
}

#[test]
fn glob_patterns_reject_parent_components_and_absolute_paths() {
    assert!(compile_relative_glob("../secret").is_err());
    assert!(compile_relative_glob("src/../../secret").is_err());
    assert!(compile_relative_glob("/etc/passwd").is_err());
}
