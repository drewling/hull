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

#[test]
fn content_pages_preserve_utf8_long_lines_and_cross_empty_files() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("a.txt"), "no match\n").unwrap();
    let long = format!("needle{}\n", "界".repeat(6000));
    fs::write(root.path().join("b.txt"), &long).unwrap();
    fs::write(root.path().join("c.txt"), "needle last\n").unwrap();
    let cancel = CancellationToken::new();
    let request = request(root.path(), ProjectId::new(), &cancel);
    let mut cursor = None;
    let mut text = String::new();
    let mut finished = false;
    for index in 0..20 {
        let raw = page(&Request {
            cursor: cursor.as_deref(),
            ..request
        })
        .unwrap();
        assert!(raw.len() <= 131_072);
        let result: Value = serde_json::from_str(&raw).unwrap();
        if index == 0 {
            assert_eq!(result["segments"].as_array().unwrap().len(), 0);
            assert_eq!(result["has_more"], true);
        }
        for segment in result["segments"].as_array().unwrap() {
            text.push_str(segment["text"].as_str().unwrap());
        }
        cursor = result["next_cursor"].as_str().map(str::to_owned);
        if cursor.is_none() {
            finished = true;
            break;
        }
    }
    assert!(finished);
    assert_eq!(text, format!("{long}needle last\n"));
}

#[test]
fn content_cursor_rejects_query_content_and_ignore_changes() {
    let root = tempfile::tempdir().unwrap();
    let content = "needle first\nneedle second\nneedle third\n";
    fs::write(root.path().join("a.txt"), content).unwrap();
    let cancel = CancellationToken::new();
    let mut request = request(root.path(), ProjectId::new(), &cancel);
    let result: Value = serde_json::from_str(&page(&request).unwrap()).unwrap();
    let cursor = result["next_cursor"].as_str().unwrap();
    request.cursor = Some(cursor);
    request.case_insensitive = true;
    assert!(matches!(page(&request), Err(PageError::StaleCursor)));
    request.case_insensitive = false;
    fs::write(root.path().join("a.txt"), content.replace("third", "other")).unwrap();
    assert!(matches!(page(&request), Err(PageError::StaleCursor)));
    fs::write(root.path().join("a.txt"), content).unwrap();
    fs::write(root.path().join(".agentignore"), "a.txt\n").unwrap();
    assert!(matches!(page(&request), Err(PageError::StaleCursor)));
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

#[test]
fn content_pages_search_beyond_old_file_and_match_limits() {
    let root = tempfile::tempdir().unwrap();
    let prefix = "unmatched filler\n".repeat(70000);
    fs::write(
        root.path().join("a.txt"),
        format!("{prefix}{}", "needle\n".repeat(10001)),
    )
    .unwrap();
    let cancel = CancellationToken::new();
    let mut request = request(root.path(), ProjectId::new(), &cancel);
    request.limit = 250;
    let mut cursor = None;
    let mut matches = 0;
    for _ in 0..50 {
        let result: Value = serde_json::from_str(
            &page(&Request {
                cursor: cursor.as_deref(),
                ..request
            })
            .unwrap(),
        )
        .unwrap();
        matches += result["segments"].as_array().unwrap().len();
        cursor = result["next_cursor"].as_str().map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    assert!(cursor.is_none());
    assert_eq!(matches, 10001);
    cancel.cancel();
    request.cursor = None;
    assert!(matches!(page(&request), Err(PageError::Cancelled)));
}
