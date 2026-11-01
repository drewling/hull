use super::{PageError, Request, page};
use hull_core::ProjectId;
use serde_json::Value;
use std::{fs, path::Path};
use tokio_util::sync::CancellationToken;

fn request<'a>(root: &'a Path, project: ProjectId, cancel: &'a CancellationToken) -> Request<'a> {
    Request {
        project,
        root,
        path: None,
        pattern: "needle",
        glob: Some("*.txt"),
        case_insensitive: false,
        limit: 2,
        cursor: None,
        cancellation: cancel,
    }
}





#[cfg(unix)]
#[test]
fn content_continuation_rejects_replaced_symlink_and_forged_file() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("a.txt"),
        "needle one\nneedle two\nneedle three\n",
    )
    .unwrap();
    fs::write(outside.path().join("secret.txt"), "needle secret\n").unwrap();
    let cancel = CancellationToken::new();
    let request = request(root.path(), ProjectId::new(), &cancel);
    let result: Value = serde_json::from_str(&page(&request).unwrap()).unwrap();
    let cursor = result["next_cursor"].as_str().unwrap();
    let mut forged: Value = serde_json::from_str(cursor).unwrap();
    forged["file"]["path"] = "../secret.txt".into();
    let forged = serde_json::to_string(&forged).unwrap();
    assert!(matches!(
        page(&Request {
            cursor: Some(&forged),
            ..request
        }),
        Err(PageError::StaleCursor)
    ));
    fs::remove_file(root.path().join("a.txt")).unwrap();
    std::os::unix::fs::symlink(outside.path().join("secret.txt"), root.path().join("a.txt"))
        .unwrap();
    assert!(matches!(
        page(&Request {
            cursor: Some(cursor),
            ..request
        }),
        Err(PageError::StaleCursor)
    ));
}


