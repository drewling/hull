use hull_runtime::capture_login_shell_environment;
use std::{
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;

fn controlled_shell(root: &Path, body: &str) -> PathBuf {
    let path = root.join("login-shell");
    std::fs::write(
        &path,
        format!("#!/bin/sh\n[ \"$1\" = -l ] && [ \"$2\" = -c ] || exit 9\n{body}\n"),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    path
}

#[tokio::test]
async fn login_shell_noise_and_non_utf8_home_are_safely_captured() {
    let root = tempfile::tempdir().unwrap();
    let shell = controlled_shell(
        root.path(),
        "printf 'startup noise\\n'; HOME=$(printf '/tmp/a=\\377'); export HOME; exec /bin/sh -c \"$3\"",
    );
    let captured = capture_login_shell_environment(&shell, Vec::new(), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(
        captured.user_root().unwrap().as_os_str().as_bytes(),
        b"/tmp/a=\xff"
    );
    assert!(!format!("{captured:?}").contains("/tmp/a="));
}

#[tokio::test]
async fn exited_login_shell_still_cleans_up_background_pipe_holders() {
    let root = tempfile::tempdir().unwrap();
    let shell = controlled_shell(root.path(), "/bin/sleep 30 & exec /bin/sh -c \"$3\"");
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        capture_login_shell_environment(&shell, Vec::new(), CancellationToken::new()),
    )
    .await
    .expect("background pipe holder must be cleaned up")
    .unwrap();
}

#[tokio::test]
async fn malformed_or_failed_login_shell_never_exposes_output_in_errors() {
    let root = tempfile::tempdir().unwrap();
    for body in [
        "printf 'sensitive-test'; exit 7",
        "printf 'sensitive-test\\0'; exit 0",
        "id=$(printf '%s' \"$3\" | /usr/bin/sed -n 's/.*HULL_LOGIN_ENV_START_\\([0-9a-f]*\\).*/\\1/p'); printf '\\0HULL_LOGIN_ENV_START_%s\\0BAD-NO-EQUALS\\0HULL_LOGIN_ENV_END_%s\\0' \"$id\" \"$id\"",
        "id=$(printf '%s' \"$3\" | /usr/bin/sed -n 's/.*HULL_LOGIN_ENV_START_\\([0-9a-f]*\\).*/\\1/p'); printf '\\0HULL_LOGIN_ENV_START_%s\\0BAD KEY=value\\0HULL_LOGIN_ENV_END_%s\\0' \"$id\" \"$id\"",
        "printf 'sensitive-test'; /usr/bin/head -c 1100000 /dev/zero; exec /bin/sh -c \"$3\"",
    ] {
        let shell = controlled_shell(root.path(), body);
        let error = capture_login_shell_environment(&shell, Vec::new(), CancellationToken::new())
            .await
            .unwrap_err();
        assert!(!error.to_string().contains("sensitive-test"));
        assert!(!format!("{error:?}").contains("sensitive-test"));
    }
}

#[tokio::test]
async fn cancelling_started_login_shell_kills_its_process_group() {
    let root = tempfile::tempdir().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let pid_file = root.path().join("pid");
    let shell = controlled_shell(
        root.path(),
        &format!(
            "/bin/sleep 30 & printf '%s %s' \"$$\" \"$!\" > '{}'; printf x | /usr/bin/nc -w 1 127.0.0.1 {port}; wait",
            pid_file.display()
        ),
    );
    let cancellation = CancellationToken::new();
    let token = cancellation.clone();
    let task =
        tokio::spawn(
            async move { capture_login_shell_environment(&shell, Vec::new(), token).await },
        );
    tokio::time::timeout(std::time::Duration::from_secs(5), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let pids = std::fs::read_to_string(pid_file).unwrap();
    let mut pids = pids
        .split_whitespace()
        .map(|pid| pid.parse::<i32>().unwrap());
    let pid = pids.next().unwrap();
    let descendant = pids.next().unwrap();
    // SAFETY: signal zero only checks whether the controlled descendant exists.
    assert_eq!(unsafe { libc::kill(descendant, 0) }, 0);
    cancellation.cancel();
    let result = tokio::time::timeout(std::time::Duration::from_secs(15), task)
        .await
        .expect("cancel must finish")
        .unwrap();
    assert!(result.is_err());
    // SAFETY: querying a negative PID checks the process group without signalling it.
    assert_eq!(unsafe { libc::kill(-pid, 0) }, -1);
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ESRCH)
    );
}

#[tokio::test]
async fn timed_out_login_shell_falls_back_after_process_group_cleanup() {
    let root = tempfile::tempdir().unwrap();
    let pid_file = root.path().join("pid");
    let shell = controlled_shell(
        root.path(),
        &format!(
            "/bin/sleep 30 & printf '%s %s' \"$$\" \"$!\" > '{}'; wait",
            pid_file.display()
        ),
    );
    let started_at = tokio::time::Instant::now();
    let environment = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        capture_login_shell_environment(
            &shell,
            vec![
                ("HOME".into(), root.path().as_os_str().to_owned()),
                ("PATH".into(), "/usr/bin:/bin".into()),
            ],
            CancellationToken::new(),
        ),
    )
    .await
    .expect("fallback must follow the shell timeout and process cleanup")
    .unwrap();
    assert!(started_at.elapsed() >= std::time::Duration::from_secs(3));
    assert_eq!(environment.user_root(), Some(root.path()));
    let pids = std::fs::read_to_string(pid_file).unwrap();
    let pid: i32 = pids.split_whitespace().next().unwrap().parse().unwrap();
    assert_eq!(
        pids.split_whitespace().count(),
        2,
        "shell started a descendant"
    );
    // SAFETY: querying a negative PID checks the process group without signalling it.
    assert_eq!(unsafe { libc::kill(-pid, 0) }, -1);
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ESRCH)
    );
}

#[tokio::test]
async fn cancelled_login_shell_does_not_start_a_child() {
    let root = tempfile::tempdir().unwrap();
    let marker = root.path().join("must-not-run");
    let shell = controlled_shell(
        root.path(),
        &format!("touch '{}'; exec /bin/sh -c \"$3\"", marker.display()),
    );
    let cancellation = CancellationToken::new();
    cancellation.cancel();
    assert!(
        capture_login_shell_environment(&shell, Vec::new(), cancellation)
            .await
            .is_err()
    );
    assert!(!marker.exists());
}
