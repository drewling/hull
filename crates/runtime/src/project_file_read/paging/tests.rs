use super::*;
use serde_json::{Value, json};
use std::{fs, path::Path};

fn page(root: &Path, path: &str, arguments: &Value) -> Result<Value, PageError> {
    let request = Request::parse(arguments)?;
    let page = read(
        &BoundProjectRoot::open(fs::canonicalize(root).unwrap()).unwrap(),
        &ProjectRelativePath::new(path.to_owned()).unwrap(),
        &request,
        &CancellationToken::new(),
    )?;
    let outcome = page.outcome;
    let ToolOutcome::Success { content } = outcome else {
        panic!("expected successful read")
    };
    let ContentBlock::Text { text } = &content[0] else {
        panic!("expected page JSON")
    };
    assert!(text.len() <= MAX_RESPONSE_BYTES);
    Ok(serde_json::from_str(text).unwrap())
}

#[cfg(unix)]
#[test]
fn opened_first_page_reads_original_file_after_target_replacement() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("file.txt");
    let original = "trusted".repeat(20_000);
    fs::write(&target, &original).unwrap();
    let bound = BoundProjectRoot::open(fs::canonicalize(root.path()).unwrap()).unwrap();
    let relative = ProjectRelativePath::new("file.txt").unwrap();
    let file = open_bound(&bound, &relative).unwrap();
    assert!(file.metadata().unwrap().len() > super::super::MAX_INLINE_PROJECT_READ_BYTES);
    fs::rename(&target, root.path().join("original.txt")).unwrap();
    fs::write(&target, "replacement secret").unwrap();
    let result = read_file(file, &Request::first_page(), &CancellationToken::new()).unwrap();
    assert_eq!(result.version, ContentHash::sha256(original.as_bytes()));
    let ToolOutcome::Success { content } = result.outcome else {
        panic!("expected page");
    };
    let [ContentBlock::Text { text }] = content.as_slice() else {
        panic!("expected text");
    };
    assert!(text.contains("trusted"));
    assert!(!text.contains("replacement secret"));
}

#[test]
fn large_utf8_pages_reconstruct_content_and_reject_a_stale_version() {
    let root = tempfile::tempdir().unwrap();
    let original = "a\"\n🦀é".repeat(130_000);
    assert!(original.len() > crate::MAX_PROJECT_FILE_BYTES);
    fs::write(root.path().join("text.txt"), &original).unwrap();

    let mut arguments = json!({"offset": 0, "max_bytes": 65535});
    let mut reconstructed = String::new();
    loop {
        let result = page(root.path(), "text.txt", &arguments).unwrap();
        assert_eq!(
            result["version"],
            ContentHash::sha256(original.as_bytes()).as_str()
        );
        assert_eq!(result["offset"], reconstructed.len() as u64);
        assert_eq!(result["total_bytes"], original.len() as u64);
        reconstructed.push_str(result["text"].as_str().unwrap());
        assert_eq!(result["end_offset"], reconstructed.len() as u64);
        if !result["has_more"].as_bool().unwrap() {
            assert!(result["next_offset"].is_null());
            assert_eq!(result["complete"], false);
            break;
        }
        arguments = json!({
            "offset": result["next_offset"],
            "version": result["version"],
            "max_bytes": 65535
        });
    }
    assert_eq!(reconstructed, original);

    fs::write(root.path().join("text.txt"), original.replace('a', "b")).unwrap();
    assert!(matches!(
        page(root.path(), "text.txt", &arguments),
        Err(PageError::Changed)
    ));
}

#[test]
fn pages_reject_invalid_utf8_offsets_and_malformed_file_content() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("text.txt");
    fs::write(&path, "a🦀bc").unwrap();
    let first = page(root.path(), "text.txt", &json!({"offset":0,"max_bytes":4})).unwrap();
    assert_eq!(first["text"], "a");
    assert_eq!(first["next_offset"], 1);
    assert!(matches!(
        page(
            root.path(),
            "text.txt",
            &json!({"offset":2,"version":first["version"]})
        ),
        Err(PageError::InvalidPage)
    ));
    assert!(matches!(
        Request::parse(&json!({"offset":1})),
        Err(PageError::InvalidPage)
    ));

    let mut malformed = vec![b'a'; 8191];
    malformed.extend_from_slice("🦀".as_bytes());
    malformed.push(0xff);
    fs::write(&path, &malformed).unwrap();
    assert!(matches!(
        page(root.path(), "text.txt", &json!({"offset":0,"max_bytes":4})),
        Err(PageError::InvalidUtf8)
    ));
    malformed.pop();
    malformed.pop();
    fs::write(&path, &malformed).unwrap();
    assert!(matches!(
        page(root.path(), "text.txt", &json!({"offset":0})),
        Err(PageError::InvalidUtf8)
    ));

    fs::write(&path, "").unwrap();
    let empty = page(root.path(), "text.txt", &json!({"offset":0})).unwrap();
    assert_eq!(empty["complete"], true);
    assert_eq!(empty["has_more"], false);
}

#[test]
fn cancelled_page_scans_return_no_partial_success() {
    struct CancellingReader {
        cancellation: CancellationToken,
    }
    impl Read for CancellingReader {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            buffer[0] = b'a';
            self.cancellation.cancel();
            Ok(1)
        }
    }

    let cancellation = CancellationToken::new();
    let request = Request::parse(&json!({"offset":0})).unwrap();
    assert!(matches!(
        scan(
            &mut CancellingReader {
                cancellation: cancellation.clone()
            },
            100,
            &request,
            &cancellation
        ),
        Err(PageError::Cancelled)
    ));
}

#[cfg(unix)]
#[test]
fn paged_reads_reject_symlinks_and_nonregular_files() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    let external = tempfile::tempdir().unwrap();
    fs::write(external.path().join("secret.txt"), "secret").unwrap();
    symlink(
        external.path().join("secret.txt"),
        root.path().join("text.txt"),
    )
    .unwrap();
    assert!(matches!(
        page(root.path(), "text.txt", &json!({"offset":0})),
        Err(PageError::Read)
    ));

    fs::remove_file(root.path().join("text.txt")).unwrap();
    fs::create_dir(root.path().join("text.txt")).unwrap();
    assert!(matches!(
        page(root.path(), "text.txt", &json!({"offset":0})),
        Err(PageError::Read)
    ));

    symlink(external.path(), root.path().join("linked")).unwrap();
    let request = Request::parse(&json!({"offset":0})).unwrap();
    assert!(matches!(
        read(
            &BoundProjectRoot::open(fs::canonicalize(root.path()).unwrap()).unwrap(),
            &ProjectRelativePath::new("linked/secret.txt".to_owned()).unwrap(),
            &request,
            &CancellationToken::new()
        ),
        Err(PageError::Read)
    ));
}
