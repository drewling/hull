use super::{GlobPageRequest, PageError, glob_page};
use hull_core::ProjectId;
use serde_json::Value;
use std::{fs, path::Path};
use tokio_util::sync::CancellationToken;

// macOS rejects these filename bytes before the search can inspect them.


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
