use super::*;
use serde_json::{Value, json};
use std::fs;

fn page(root: &Path, arguments: &Value) -> Result<Value, PageError> {
    let request = Request::parse(arguments)?;
    let result = read(
        root,
        &ProjectRelativePath::new("text.txt").unwrap(),
        &request,
        &CancellationToken::new(),
    )?;
    let ToolOutcome::Success { content } = result else {
        panic!("expected successful read")
    };
    let ContentBlock::Text { text } = &content[0] else {
        panic!("expected page text")
    };
    assert!(text.len() <= MAX_RESPONSE_BYTES);
    Ok(serde_json::from_str(text).unwrap())
}

#[test]
fn large_utf8_pages_reconstruct_content_without_gaps_and_pin_version() {
    let root = tempfile::tempdir().unwrap();
    let original = "a\"\n🦀é".repeat(130_000);
    assert!(original.len() > crate::MAX_PROJECT_FILE_BYTES);
    fs::write(root.path().join("text.txt"), &original).unwrap();
    let mut arguments = json!({"offset": 0, "max_bytes": 65535});
    let mut reconstructed = String::new();
    loop {
        let result = page(root.path(), &arguments).unwrap();
        assert_eq!(
            result["version"],
            ContentHash::sha256(original.as_bytes()).as_str()
        );
        assert_eq!(result["offset"], reconstructed.len() as u64);
        assert_eq!(result["total_bytes"], original.len() as u64);
        assert_eq!(result["edit_receipt"], false);
        reconstructed.push_str(result["text"].as_str().unwrap());
        assert_eq!(result["end_offset"], reconstructed.len() as u64);
        if !result["has_more"].as_bool().unwrap() {
            assert!(result["next_offset"].is_null());
            assert_eq!(
                result["complete"], false,
                "last page is not full-file coverage"
            );
            break;
        }
        arguments =
            json!({"offset":result["next_offset"], "version":result["version"], "max_bytes":65535});
    }
    assert_eq!(reconstructed, original);
    fs::write(root.path().join("text.txt"), original.replace('a', "b")).unwrap();
    assert!(matches!(
        page(root.path(), &arguments),
        Err(PageError::Changed)
    ));
}

#[test]
fn pages_reject_invalid_boundaries_and_malformed_utf8_even_outside_page() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("text.txt");
    fs::write(&file, "a🦀bc").unwrap();
    let first = page(root.path(), &json!({"offset":0,"max_bytes":4})).unwrap();
    assert_eq!(first["text"], "a");
    assert_eq!(first["next_offset"], 1);
    assert!(matches!(
        page(root.path(), &json!({"offset":2,"version":first["version"]})),
        Err(PageError::InvalidPage)
    ));
    assert!(matches!(
        page(root.path(), &json!({"offset":1})),
        Err(PageError::InvalidPage)
    ));
    let mut malformed = vec![b'a'; 8191];
    malformed.extend_from_slice("🦀".as_bytes());
    malformed.push(0xff);
    fs::write(&file, &malformed).unwrap();
    assert!(matches!(
        page(root.path(), &json!({"offset":0,"max_bytes":4})),
        Err(PageError::InvalidUtf8)
    ));
    malformed.pop();
    malformed.pop();
    fs::write(&file, &malformed).unwrap();
    assert!(matches!(
        page(root.path(), &json!({"offset":0})),
        Err(PageError::InvalidUtf8)
    ));
    fs::write(&file, "").unwrap();
    let empty = page(root.path(), &json!({"offset":0})).unwrap();
    assert_eq!(empty["complete"], true);
    assert_eq!(empty["edit_receipt"], false);
    assert_eq!(empty["has_more"], false);
}

#[test]
fn continuation_page_error_names_the_missing_version_field() {
    let Err(error) = Request::parse(&json!({"offset":1,"max_bytes":64})) else {
        panic!("continuation without a version must be rejected")
    };
    let ToolOutcome::Error { code, message } = error.outcome() else {
        panic!("expected invalid page error")
    };
    assert_eq!(code, "invalid_file_page");
    assert!(message.contains("version"));
    assert!(message.contains("returned version token"));
}

#[test]
fn page_cancellation_never_returns_partial_success() {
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
        page(root.path(), &json!({"offset":0})),
        Err(PageError::Read)
    ));
    fs::remove_file(root.path().join("text.txt")).unwrap();
    fs::create_dir(root.path().join("text.txt")).unwrap();
    assert!(matches!(
        page(root.path(), &json!({"offset":0})),
        Err(PageError::Read)
    ));
    symlink(external.path(), root.path().join("linked")).unwrap();
    let request = Request::parse(&json!({"offset":0})).unwrap();
    assert!(matches!(
        read(
            root.path(),
            &ProjectRelativePath::new("linked/secret.txt").unwrap(),
            &request,
            &CancellationToken::new()
        ),
        Err(PageError::Read)
    ));
}
