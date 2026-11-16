//! Actual CLI preview checks share the isolated provider-free help fixture.
use super::cli_help::{assert_unique_host_lead, command, durable_counts, fixture, succeeded};
use serde_json::Value;
use std::{fs, io::Write as _, process::Stdio};

#[test]
fn init_previews_missing_and_existing_instructions_without_rewriting() {
    let root = fixture();
    let target = root.path().join("project/AGENTS.md");
    let first = command(root.path())
        .args(["-p", "/init", "--output-format", "stream-json"])
        .output()
        .unwrap();
    let value: Value = serde_json::from_str(succeeded(&first)).unwrap();
    assert_eq!(value["type"], "command.init_preview");
    assert_eq!(value["target_exists"], false);
    assert_eq!(value["instruction_written"], false);
    assert!(
        value["answer"]
            .as_str()
            .unwrap()
            .contains("Starter proposal")
    );
    assert!(
        value["bootstrap_notice"]
            .as_str()
            .unwrap()
            .contains("identity/project")
    );
    assert!(!target.exists());
    let before = durable_counts(root.path());
    assert_eq!((before.0, before.1, before.2), (1, 0, 0));
    assert_unique_host_lead(root.path());
    let original = "# Human instructions\r\n\nKeep café exactly.\n";
    fs::write(&target, original).unwrap();
    let output = command(root.path())
        .args(["-p", "/init", "--output-format", "stream-json"])
        .output()
        .unwrap();
    let value: Value = serde_json::from_str(succeeded(&output)).unwrap();
    assert_eq!(value["target_exists"], true);
    assert_eq!(value["proposed_content"], original);
    assert!(
        value["answer"]
            .as_str()
            .unwrap()
            .contains("Existing instructions preserved verbatim")
    );
    let plain = command(root.path()).args(["-p", "/init"]).output().unwrap();
    assert!(succeeded(&plain).contains("No instruction files were written"));
    assert_eq!(fs::read_to_string(&target).unwrap(), original);
    assert_eq!(durable_counts(root.path()), before);
}

#[test]
fn init_pipe_commands_remain_local_with_or_without_prompt() {
    let root = fixture();
    let mut piped = command(root.path())
        .args(["-p", "--output-format", "stream-json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    piped.stdin.take().unwrap().write_all(b"/init").unwrap();
    let piped = piped.wait_with_output().unwrap();
    let value: Value = serde_json::from_slice(succeeded(&piped).as_bytes()).unwrap();
    assert_eq!(value["type"], "command.init_preview");
    assert_eq!(value["target_exists"], false);

    let mut explicit = command(root.path())
        .args(["-p", "/init", "--output-format", "stream-json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    explicit
        .stdin
        .take()
        .unwrap()
        .write_all(b"context that local init must ignore")
        .unwrap();
    let explicit = explicit.wait_with_output().unwrap();
    let value: Value = serde_json::from_slice(succeeded(&explicit).as_bytes()).unwrap();
    assert_eq!(value["type"], "command.init_preview");
    assert_eq!(value["target_exists"], false);
    assert!(!root.path().join("project/AGENTS.md").exists());
    let counts = durable_counts(root.path());
    assert_eq!((counts.0, counts.1, counts.2), (1, 0, 0));
}

#[cfg(unix)]
#[test]
fn init_rejects_unsafe_or_unreadable_instruction_targets_without_work() {
    use std::os::unix::{ffi::OsStrExt, fs::symlink};
    let root = fixture();
    succeeded(&command(root.path()).args(["-p", "/help"]).output().unwrap());
    let before = durable_counts(root.path());
    let target = root.path().join("project/AGENTS.md");
    let outside = root.path().join("outside.md");
    fs::write(&outside, "PRIVATE OUTSIDE CONTENT").unwrap();
    symlink(&outside, &target).unwrap();
    assert_preview_fails(root.path(), "regular non-symlink");
    fs::remove_file(&target).unwrap();
    fs::create_dir(&target).unwrap();
    assert_preview_fails(root.path(), "regular non-symlink");
    fs::remove_dir(&target).unwrap();
    let fifo_path = std::ffi::CString::new(target.as_os_str().as_bytes()).unwrap();
    // SAFETY: fifo_path is a live NUL-terminated path in the isolated fixture.
    assert_eq!(unsafe { libc::mkfifo(fifo_path.as_ptr(), 0o600) }, 0);
    assert_preview_fails(root.path(), "regular non-symlink");
    fs::remove_file(&target).unwrap();
    fs::write(&target, [0xff, 0xfe]).unwrap();
    assert_preview_fails(root.path(), "not UTF-8");
    fs::write(&target, vec![b'x'; 65_537]).unwrap();
    assert_preview_fails(root.path(), "64 KiB");
    assert_eq!(fs::metadata(&target).unwrap().len(), 65_537);
    assert_eq!(
        fs::read_to_string(&outside).unwrap(),
        "PRIVATE OUTSIDE CONTENT"
    );
    assert_eq!(durable_counts(root.path()), before);
}

#[cfg(unix)]
fn assert_preview_fails(root: &std::path::Path, expected: &str) {
    let output = command(root).args(["-p", "/init"]).output().unwrap();
    assert!(!output.status.success());
    assert_eq!(output.stdout, b"");
    assert!(String::from_utf8_lossy(&output.stderr).contains(expected));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("PRIVATE OUTSIDE CONTENT"));
}
