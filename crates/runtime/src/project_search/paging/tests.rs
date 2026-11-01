use super::{GlobPageRequest, PageError, glob_page};
use hull_core::ProjectId;
use serde_json::Value;
use std::{collections::BTreeSet, fs, path::Path};
use tokio_util::sync::CancellationToken;

// macOS rejects these filename bytes before the search can inspect them.
#[cfg(target_os = "linux")]
#[test]
fn unrepresentable_paths_fail_instead_of_aliasing_cursor_names() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    let root = tempfile::tempdir().unwrap();
    let nested = root.path().join(OsString::from_vec(vec![0xff]));
    fs::create_dir(&nested).unwrap();
    for path in [root.path(), nested.as_path()] {
        assert!(matches!(
            glob_page(GlobPageRequest {
                project: ProjectId::new(),
                root: path,
                path: None,
                pattern: "*",
                limit: 2,
                scan_limit: 20,
                cursor: None,
                cancellation: &CancellationToken::new(),
            }),
            Err(PageError::Failed)
        ));
    }
}

fn page(root: &Path, project: ProjectId, cursor: Option<&str>, scan_limit: usize) -> Value {
    serde_json::from_str(
        &glob_page(GlobPageRequest {
            project,
            root,
            path: None,
            pattern: "*.rs",
            limit: 2,
            scan_limit,
            cursor,
            cancellation: &CancellationToken::new(),
        })
        .unwrap(),
    )
    .unwrap()
}

#[test]
fn pages_cross_scan_and_result_boundaries_without_losing_nested_paths() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("a")).unwrap();
    for path in ["a/x.rs", "a/y.rs", "a.rs", "b.rs", "c.rs"] {
        fs::write(root.path().join(path), "").unwrap();
    }
    fs::write(root.path().join(".agentignore"), "c.rs\n").unwrap();
    let project = ProjectId::new();
    let mut cursor = None;
    let mut paths = Vec::new();
    let mut finished = false;
    for _ in 0..20 {
        let value = page(root.path(), project, cursor.as_deref(), 2);
        paths.extend(
            value["paths"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().to_owned()),
        );
        if !value["has_more"].as_bool().unwrap() {
            finished = true;
            break;
        }
        assert!(value["unscanned_matches"].is_null());
        cursor = Some(value["next_cursor"].as_str().unwrap().to_owned());
    }
    assert!(finished);
    assert_eq!(paths, ["a/x.rs", "a/y.rs", "a.rs", "b.rs"]);
}

#[test]
fn cursor_rejects_another_project_query_or_page_size() {
    let root = tempfile::tempdir().unwrap();
    for path in ["a.rs", "b.rs", "c.rs"] {
        fs::write(root.path().join(path), "").unwrap();
    }
    let project = ProjectId::new();
    let first = page(root.path(), project, None, 20);
    let cursor = first["next_cursor"].as_str().unwrap();
    for (project, pattern, limit) in [
        (ProjectId::new(), "*.rs", 2),
        (project, "*.txt", 2),
        (project, "*.rs", 1),
    ] {
        let result = glob_page(GlobPageRequest {
            project,
            root: root.path(),
            path: None,
            pattern,
            limit,
            scan_limit: 20,
            cursor: Some(cursor),
            cancellation: &CancellationToken::new(),
        });
        assert!(matches!(result, Err(PageError::StaleCursor)));
    }
}

#[test]
fn missing_frontier_does_not_restart_or_claim_filesystem_snapshot() {
    let root = tempfile::tempdir().unwrap();
    for path in ["a.rs", "b.rs", "c.rs"] {
        fs::write(root.path().join(path), "").unwrap();
    }
    let project = ProjectId::new();
    let first = page(root.path(), project, None, 20);
    fs::remove_file(root.path().join("b.rs")).unwrap();
    fs::write(root.path().join("aa.rs"), "").unwrap();
    let next = page(root.path(), project, first["next_cursor"].as_str(), 20);
    assert_eq!(next["paths"], serde_json::json!(["c.rs"]));
    assert!(
        next["consistency"]
            .as_str()
            .unwrap()
            .contains("not a snapshot")
    );
}

#[test]
fn path_pages_reach_files_beyond_the_former_twenty_thousand_entry_ceiling() {
    let root = tempfile::tempdir().unwrap();
    for index in 0..20_005 {
        fs::write(root.path().join(format!("{index:05}.rs")), "").unwrap();
    }
    let project = ProjectId::new();
    let sparse_page = |cursor: Option<&str>| -> Value {
        serde_json::from_str(
            &glob_page(GlobPageRequest {
                project,
                root: root.path(),
                path: None,
                pattern: "20004.rs",
                limit: 250,
                scan_limit: 20_000,
                cursor,
                cancellation: &CancellationToken::new(),
            })
            .unwrap(),
        )
        .unwrap()
    };
    let sparse_first = sparse_page(None);
    assert_eq!(sparse_first["paths"], serde_json::json!([]));
    assert_eq!(sparse_first["has_more"], true);
    assert!(sparse_first["unscanned_matches"].is_null());
    let sparse_last = sparse_page(sparse_first["next_cursor"].as_str());
    assert_eq!(sparse_last["paths"], serde_json::json!(["20004.rs"]));
    assert_eq!(sparse_last["has_more"], false);
    let mut cursor = None;
    let mut seen = BTreeSet::new();
    let mut finished = false;
    for _ in 0..100 {
        let value: Value = serde_json::from_str(
            &glob_page(GlobPageRequest {
                project,
                root: root.path(),
                path: None,
                pattern: "*.rs",
                limit: 250,
                scan_limit: 20_000,
                cursor: cursor.as_deref(),
                cancellation: &CancellationToken::new(),
            })
            .unwrap(),
        )
        .unwrap();
        for path in value["paths"].as_array().unwrap() {
            assert!(seen.insert(path.as_str().unwrap().to_owned()));
        }
        if !value["has_more"].as_bool().unwrap() {
            finished = true;
            break;
        }
        cursor = Some(value["next_cursor"].as_str().unwrap().to_owned());
    }
    assert!(finished);
    assert_eq!(seen.len(), 20_005);
    assert!(seen.contains("20004.rs"));
}

#[cfg(unix)]
#[test]
fn pages_never_follow_symlinks_and_cancellation_stops_traversal() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("secret.rs"), "").unwrap();
    std::os::unix::fs::symlink(outside.path(), root.path().join("linked")).unwrap();
    assert_eq!(
        page(root.path(), ProjectId::new(), None, 20)["paths"],
        serde_json::json!([])
    );
    let cancellation = CancellationToken::new();
    cancellation.cancel();
    assert!(matches!(
        glob_page(GlobPageRequest {
            project: ProjectId::new(),
            root: root.path(),
            path: None,
            pattern: "*.rs",
            limit: 2,
            scan_limit: 20,
            cursor: None,
            cancellation: &cancellation,
        }),
        Err(PageError::Cancelled)
    ));
}
