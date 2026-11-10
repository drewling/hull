use super::*;
use std::{
    process::{Child, Stdio},
    thread,
    time::{Duration, Instant},
};

struct RunningHull(Child);

impl RunningHull {
    fn start(data_dir: &Path) -> Self {
        let child = Command::new(env!("CARGO_BIN_EXE_hull"))
            .arg("run")
            .env("HULL_DATA_DIR", data_dir)
            .env("HULL_DISABLE_OPENAI_SIWC_KEYCHAIN", "1")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("start headless hull run");
        Self(child)
    }

    fn wait_until_store_is_owned(&mut self, data_dir: &Path) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = self.0.try_wait().expect("check hull run process") {
                panic!("hull run exited before taking the Store: {status}");
            }
            let status = Command::new(env!("CARGO_BIN_EXE_hull"))
                .args(["status", "--json"])
                .env("HULL_DATA_DIR", data_dir)
                .env("HULL_DISABLE_OPENAI_SIWC_KEYCHAIN", "1")
                .output()
                .expect("check Store ownership through the CLI");
            if !status.status.success()
                && String::from_utf8_lossy(&status.stderr)
                    .contains("another Hull is using this store")
            {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "hull run did not take Store ownership; status output: {}",
                String::from_utf8_lossy(&status.stderr)
            );
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn kill(mut self) {
        self.0.kill().expect("kill headless hull run");
        let status = self.0.wait().expect("reap killed hull run");
        assert!(!status.success(), "hull run should be force-stopped");
    }
}

impl Drop for RunningHull {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

#[tokio::test]
async fn headless_run_reopens_the_store_and_keeps_seats_after_process_kill() {
    let data_dir = TempDir::new().expect("scratch CLI data directory");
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

    let mut first_run = RunningHull::start(data_dir.path());
    first_run.wait_until_store_is_owned(data_dir.path());
    first_run.kill();

    let mut restarted_run = RunningHull::start(data_dir.path());
    restarted_run.wait_until_store_is_owned(data_dir.path());
    restarted_run.kill();

    let seats = Command::new(env!("CARGO_BIN_EXE_hull"))
        .args(["seats", "--json"])
        .env("HULL_DATA_DIR", data_dir.path())
        .env("HULL_DISABLE_OPENAI_SIWC_KEYCHAIN", "1")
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
