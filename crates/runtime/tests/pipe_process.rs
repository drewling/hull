use std::{
    fs, io,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use hull_runtime::cli::PipeRunLock;
use tempfile::TempDir;

fn launch_pipe(data_dir: &std::path::Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_hull"))
        .args(["-p", "hi"])
        .env("HULL_DATA_DIR", data_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("launch hull pipe command")
}

fn wait_briefly(child: &mut Child) -> io::Result<std::process::ExitStatus> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if Instant::now() >= deadline {
            child.kill()?;
            let _ = child.wait();
            panic!("hull -p waited for stdin EOF despite having a prompt argument");
        }
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn prompt_argument_does_not_wait_for_open_piped_stdin() {
    let directory = TempDir::new().unwrap();
    fs::write(
        directory.path().join("provider-routes.json"),
        "not valid json",
    )
    .unwrap();

    let mut child = launch_pipe(directory.path());
    let _stdin_kept_open = child.stdin.take().unwrap();
    let status = wait_briefly(&mut child).unwrap();
    assert!(!status.success());
    let output = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("provider route configuration"),
        "unexpected stderr: {stderr}"
    );
}

#[test]
fn pipe_without_a_provider_route_points_to_provider_settings() {
    let directory = TempDir::new().unwrap();
    let mut child = launch_pipe(directory.path());
    let _stdin_kept_open = child.stdin.take().unwrap();
    let status = wait_briefly(&mut child).unwrap();
    assert!(!status.success());
    let output = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(
            "No provider route is configured. Add one in Settings > Providers, then retry."
        ),
        "unexpected stderr: {stderr}"
    );
    assert!(!stderr.contains("--route ID"));
}

#[test]
fn concurrent_pipe_reports_lock_before_opening_store() {
    let directory = TempDir::new().unwrap();
    fs::write(
        directory.path().join("hull.sqlite"),
        "not a sqlite database",
    )
    .unwrap();
    let _lock = PipeRunLock::acquire(directory.path()).unwrap();

    let mut child = launch_pipe(directory.path());
    let _stdin_kept_open = child.stdin.take().unwrap();
    let status = wait_briefly(&mut child).unwrap();
    assert!(!status.success());
    let output = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("another hull -p command is already running"),
        "unexpected stderr: {stderr}"
    );
    assert!(
        !stderr.contains("open Hull store"),
        "store opened before lock: {stderr}"
    );
}
