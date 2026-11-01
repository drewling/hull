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
