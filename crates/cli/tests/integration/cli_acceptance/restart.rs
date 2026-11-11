use super::*;
use std::{
    fs::TryLockError,
    io::{Read, Seek, SeekFrom},
    process::Child,
    thread,
    time::{Duration, Instant},
};

struct RunningHull {
    child: Child,
    output: std::fs::File,
}

impl RunningHull {
    fn start(data_dir: &Path, keychain_suffix: &str) -> Self {
        let output = tempfile::tempfile().expect("scratch file for hull run output");
        let child = Command::new(env!("CARGO_BIN_EXE_hull"))
            .arg("run")
            .env("HULL_DATA_DIR", data_dir)
            .env("HULL_KEYCHAIN_SERVICE_SUFFIX", keychain_suffix)
            .stdout(output.try_clone().expect("share output file"))
            .stderr(output.try_clone().expect("share output file"))
            .spawn()
            .expect("start headless hull run");
        Self { child, output }
    }

    fn output(&mut self) -> String {
        let mut text = String::new();
        let read = self
            .output
            .seek(SeekFrom::Start(0))
            .and_then(|_| self.output.read_to_string(&mut text));
        read.map_or_else(|error| format!("unreadable: {error}"), |_| text)
    }

    fn wait_until_store_is_owned(&mut self, data_dir: &Path) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = self.child.try_wait().expect("check hull run process") {
                panic!(
                    "hull run exited before taking the Store: {status}\n{}",
                    self.output()
                );
            }
            // `hull status` opens the Store, so probing with it can hold the lock the starting
            // `hull run` is waiting for. Taking only the lock file never outlasts its retry wait.
            let lock = fs::File::open(data_dir.join("hull.sqlite.lock"));
            if lock.is_ok_and(|lock| matches!(lock.try_lock(), Err(TryLockError::WouldBlock))) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "hull run did not take Store ownership\n{}",
                self.output()
            );
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn kill(mut self) {
        self.child.kill().expect("kill headless hull run");
        let status = self.child.wait().expect("reap killed hull run");
        assert!(!status.success(), "hull run should be force-stopped");
    }
}

impl Drop for RunningHull {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[tokio::test]
async fn headless_run_reopens_the_store_and_keeps_seats_after_process_kill() {
    let data_dir = TempDir::new().expect("scratch CLI data directory");
    let keychain_suffix = keychain_service_suffix(data_dir.path());
    let (runtime, project) = cli::open_runtime(data_dir.path())
        .await
        .expect("open scratch Runtime");
    let seat = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Restart acceptance seat".into(),
            role: "worker".into(),
        })
        .await
        .expect("create persistent seat");
    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("close setup Runtime");

    let mut first_run = RunningHull::start(data_dir.path(), &keychain_suffix);
    first_run.wait_until_store_is_owned(data_dir.path());
    first_run.kill();

    let mut restarted_run = RunningHull::start(data_dir.path(), &keychain_suffix);
    restarted_run.wait_until_store_is_owned(data_dir.path());
    restarted_run.kill();

    let seats = Command::new(env!("CARGO_BIN_EXE_hull"))
        .args(["seats", "--json"])
        .env("HULL_DATA_DIR", data_dir.path())
        .env("HULL_KEYCHAIN_SERVICE_SUFFIX", &keychain_suffix)
        .output()
        .expect("list seats after restarting hull run");
    assert!(
        seats.status.success(),
        "hull seats failed after restart: {}",
        String::from_utf8_lossy(&seats.stderr)
    );
    let output = String::from_utf8_lossy(&seats.stdout);
    assert!(
        output.contains(&seat.to_string()),
        "the persisted seat should remain visible after restart: {output}"
    );
}
