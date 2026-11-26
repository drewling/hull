use super::{Job, process_is_running, signal_process, within_growth_limit};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::{unix::fs::PermissionsExt, unix::process::ExitStatusExt},
    process::{Command, Stdio},
};

const FIXTURE_CHILD: &str = "HULL_FOOTPRINT_TEARDOWN_CHILD";
const FIXTURE_EVENTS: &str = "HULL_FOOTPRINT_TEARDOWN_EVENTS";
const FIXTURE_MODE: &str = "HULL_FOOTPRINT_TEARDOWN_MODE";
const FIXTURE_REMOVED: &str = "HULL_FOOTPRINT_TEARDOWN_REMOVED";
const FIXTURE_PS_COUNT: &str = "HULL_FOOTPRINT_PS_COUNT";
const PROCESS_PROBE_CHILD: &str = "HULL_FOOTPRINT_PROCESS_PROBE_CHILD";
const PROCESS_PROBE_COUNT: &str = "HULL_FOOTPRINT_PROCESS_PROBE_COUNT";

#[test]
fn footprint_process_probe_retries_a_transient_missing_pid() {
    if std::env::var_os(PROCESS_PROBE_CHILD).is_some() {
        let pid = i32::try_from(std::process::id()).expect("test PID fits i32");
        assert!(process_is_running(pid).expect("retry process probe"));
        return;
    }

    let scratch = tempfile::tempdir().expect("create process probe fixture");
    let bin = scratch.path().join("bin");
    fs::create_dir(&bin).expect("create process probe bin");
    let ps = bin.join("ps");
    fs::write(
        &ps,
        r#"#!/bin/sh
if [ ! -f "$HULL_FOOTPRINT_PROCESS_PROBE_COUNT" ]; then
  : > "$HULL_FOOTPRINT_PROCESS_PROBE_COUNT"
  exit 1
fi
printf 'S\n'
"#,
    )
    .expect("write transient process probe");
    fs::set_permissions(&ps, fs::Permissions::from_mode(0o700))
        .expect("make process probe executable");
    let count = scratch.path().join("ps-count");
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").expect("read PATH")
    );
    let output = Command::new(std::env::current_exe().expect("current test executable"))
        .args([
            "--exact",
            "tests::footprint_process_probe_retries_a_transient_missing_pid",
            "--nocapture",
        ])
        .env(PROCESS_PROBE_CHILD, "1")
        .env(PROCESS_PROBE_COUNT, &count)
        .env("PATH", path)
        .output()
        .expect("run isolated process probe fixture");
    assert!(
        output.status.success(),
        "fixture failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        count.is_file(),
        "the first process probe should be transient"
    );
}

#[test]
fn footprint_job_removes_its_label_before_signalling_its_tracked_pid() {
    run_teardown_fixture(
        "success",
        "tests::footprint_job_removes_its_label_before_signalling_its_tracked_pid",
    );
}

#[test]
fn footprint_job_does_not_signal_when_label_removal_fails() {
    run_teardown_fixture(
        "failure",
        "tests::footprint_job_does_not_signal_when_label_removal_fails",
    );
}

#[test]
fn footprint_job_reports_failed_process_probe() {
    run_teardown_fixture(
        "probe-failure",
        "tests::footprint_job_reports_failed_process_probe",
    );
}

#[test]
fn footprint_job_reports_process_alive_after_sigkill() {
    run_teardown_fixture(
        "kill-confirmation-failure",
        "tests::footprint_job_reports_process_alive_after_sigkill",
    );
}

#[test]
fn signal_errors_are_reported_and_missing_process_is_not_an_error() {
    let current_pid = i32::try_from(std::process::id()).expect("test PID fits i32");
    assert!(signal_process(current_pid, i32::MAX).is_err());
    assert!(!signal_process(i32::MAX, libc::SIGTERM).expect("missing PID is already stopped"));
}

fn run_teardown_fixture(mode: &str, test_name: &str) {
    if std::env::var_os(FIXTURE_CHILD).is_some() {
        run_teardown_fixture_child(mode);
        return;
    }

    let scratch = tempfile::tempdir().expect("create teardown fixture directory");
    let bin = scratch.path().join("bin");
    fs::create_dir(&bin).expect("create fake launchctl directory");
    let launchctl = bin.join("launchctl");
    fs::write(
            &launchctl,
            "#!/bin/sh\n[ \"$1\" = remove ] && [ \"$2\" = fixture ] || exit 2\nprintf 'remove\\n' >> \"$HULL_FOOTPRINT_TEARDOWN_EVENTS\"\nif [ \"$HULL_FOOTPRINT_TEARDOWN_MODE\" = failure ]; then exit 42; fi\n: > \"$HULL_FOOTPRINT_TEARDOWN_REMOVED\"\n",
        )
        .expect("write fake launchctl");
    fs::set_permissions(&launchctl, fs::Permissions::from_mode(0o700))
        .expect("make fake launchctl executable");
    let ps_script = match mode {
        "probe-failure" => Some(
            "#!/bin/sh\nif [ -f \"$HULL_FOOTPRINT_PS_COUNT\" ]; then exit 42; fi\n: > \"$HULL_FOOTPRINT_PS_COUNT\"\nprintf 'S\\n'\n",
        ),
        "kill-confirmation-failure" => Some("#!/bin/sh\nprintf 'S\\n'\n"),
        _ => None,
    };
    if let Some(script) = ps_script {
        let ps = bin.join("ps");
        fs::write(&ps, script).expect("write fake ps");
        fs::set_permissions(&ps, fs::Permissions::from_mode(0o700))
            .expect("make fake ps executable");
    }

    let events = scratch.path().join("events");
    let removed = scratch.path().join("removed");
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").expect("read PATH")
    );
    let output = Command::new(std::env::current_exe().expect("current test executable"))
        .args(["--exact", test_name, "--nocapture"])
        .env(FIXTURE_CHILD, "1")
        .env(FIXTURE_MODE, mode)
        .env(FIXTURE_EVENTS, &events)
        .env(FIXTURE_REMOVED, &removed)
        .env(FIXTURE_PS_COUNT, scratch.path().join("ps-count"))
        .env("PATH", path)
        .output()
        .expect("run isolated teardown fixture");
    assert!(
        output.status.success(),
        "fixture failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let expected = match mode {
        "success" | "probe-failure" => "start\nremove\nterm\n",
        "failure" => "start\nremove\nsafe\n",
        "kill-confirmation-failure" => "start\nremove\n",
        _ => panic!("unknown teardown fixture mode {mode}"),
    };
    assert_eq!(
        fs::read_to_string(events).expect("read teardown events"),
        expected
    );
}

fn spawn_teardown_fixture_app(
    mode: &str,
) -> (std::process::Child, BufReader<std::process::ChildStdout>) {
    let fixture_mode = std::env::var(FIXTURE_MODE).expect("read fixture mode");
    let path = std::env::var_os("PATH").expect("read fixture PATH");
    let launchctl = std::env::split_paths(&path)
        .next()
        .expect("fixture PATH starts with fake launchctl")
        .join("launchctl");
    assert!(
        fs::read_to_string(launchctl)
            .expect("read fake launchctl")
            .contains(FIXTURE_MODE)
    );
    assert_eq!(fixture_mode, mode);

    let mut app = Command::new("python3")
            .arg("-c")
            .arg(
                "import os, signal, sys\nfrom pathlib import Path\nevents = Path(os.environ['HULL_FOOTPRINT_TEARDOWN_EVENTS'])\nremoved = Path(os.environ['HULL_FOOTPRINT_TEARDOWN_REMOVED'])\nmode = os.environ['HULL_FOOTPRINT_TEARDOWN_MODE']\nwith events.open('a') as log: log.write('start\\n')\ndef terminate(_signal, _frame):\n    with events.open('a') as log:\n        if not removed.exists(): log.write('relaunch\\n')\n        log.write('term\\n')\n    raise SystemExit(0)\nif mode == 'kill-confirmation-failure':\n    signal.signal(signal.SIGTERM, signal.SIG_IGN)\nelse:\n    signal.signal(signal.SIGTERM, terminate)\nprint('ready', flush=True)\nif mode == 'failure':\n    sys.stdin.readline()\n    with events.open('a') as log: log.write('safe\\n')\n    print('checked', flush=True)\nelse:\n    signal.pause()\n",
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("start fake footprint process");
    let mut stdout = BufReader::new(app.stdout.take().expect("capture fixture readiness"));
    let mut ready = String::new();
    stdout
        .read_line(&mut ready)
        .expect("wait for fixture readiness");
    assert_eq!(ready.trim(), "ready");
    (app, stdout)
}

fn run_failed_removal_fixture(
    mut app: std::process::Child,
    mut stdout: BufReader<std::process::ChildStdout>,
    mut job: Job,
) {
    let cleanup_result = job.cleanup();
    let remained_running = app.try_wait().expect("check tracked process").is_none();
    if remained_running {
        writeln!(
            app.stdin.as_mut().expect("open fixture control pipe"),
            "check"
        )
        .expect("request fixture signal check");
        let mut checked = String::new();
        stdout
            .read_line(&mut checked)
            .expect("wait for fixture signal check");
        assert_eq!(checked.trim(), "checked");
    }
    app.wait().expect("reap fixture process");
    let error = cleanup_result.err().map(|error| error.to_string());
    assert!(
        error
            .as_deref()
            .is_some_and(|error| error.contains("launchctl remove failed")),
        "cleanup failure must be reported, got {error:?}"
    );
    let events =
        fs::read_to_string(std::env::var(FIXTURE_EVENTS).expect("read fixture event path"))
            .expect("read events after fixture cleanup");
    assert!(
        remained_running,
        "failed removal must not signal tracked PID"
    );
    assert_eq!(events, "start\nremove\nsafe\n");
}

fn run_teardown_fixture_child(mode: &str) {
    let (mut app, stdout) = spawn_teardown_fixture_app(mode);
    let pid = i32::try_from(app.id()).expect("fixture PID fits i32");
    let mut job = Job {
        label: "fixture".into(),
        pid: Some(pid),
        cleanup_attempted: false,
    };

    match mode {
        "success" => {
            job.cleanup()
                .expect("remove label and stop tracked process");
            assert!(app.wait().expect("wait for tracked process").success());
        }
        "failure" => run_failed_removal_fixture(app, stdout, job),
        "probe-failure" => {
            let error = job.cleanup().err().map(|error| error.to_string());
            assert!(
                error
                    .as_deref()
                    .is_some_and(|error| error.contains("could not inspect footprint process")),
                "process probe failure must be reported, got {error:?}"
            );
            assert!(
                app.wait()
                    .expect("reap terminated fixture process")
                    .success()
            );
        }
        "kill-confirmation-failure" => {
            let error = job.cleanup().err().map(|error| error.to_string());
            assert!(
                error
                    .as_deref()
                    .is_some_and(|error| error.contains("remained alive after SIGKILL")),
                "post-kill liveness failure must be reported, got {error:?}"
            );
            let status = app.wait().expect("reap killed fixture process");
            assert_eq!(status.signal(), Some(libc::SIGKILL));
        }
        _ => panic!("unknown teardown fixture mode {mode}"),
    }
}

#[test]
fn footprint_launch_passes_its_scratch_tmpdir_to_the_app() {
    const CHILD: &str = "HULL_FOOTPRINT_TMPDIR_CHILD";
    const ARGS: &str = "HULL_FOOTPRINT_TMPDIR_ARGS";
    if std::env::var_os(CHILD).is_some() {
        let output = std::path::Path::new(&std::env::var(ARGS).expect("fixture output"))
            .parent()
            .expect("fixture directory")
            .to_path_buf();
        assert!(super::measure(&output.join("app"), &output, 1, 1, &output).is_err());
        return;
    }

    let scratch = tempfile::tempdir().expect("fixture directory");
    let bin = scratch.path().join("bin");
    let temp = scratch.path().join("tmp");
    fs::create_dir(&bin).expect("fixture bin");
    fs::create_dir(&temp).expect("fixture temp");
    let launchctl = bin.join("launchctl");
    fs::write(
            &launchctl,
            "#!/bin/sh\nif [ \"$1\" = submit ]; then\n  while [ \"$1\" != -- ]; do shift; done\n  shift\n  unset TMPDIR\n  \"$@\"\n  exit $?\nfi\nexit 0\n",
        )
        .expect("fake launchctl");
    fs::set_permissions(&launchctl, fs::Permissions::from_mode(0o700)).expect("executable");
    let app = scratch.path().join("app");
    fs::write(
        &app,
        "#!/bin/sh\nprintf '%s' \"${TMPDIR-}\" > \"$HULL_FOOTPRINT_TMPDIR_ARGS\"\nexit 9\n",
    )
    .expect("fake app");
    fs::set_permissions(&app, fs::Permissions::from_mode(0o700)).expect("executable");
    let args = scratch.path().join("args");
    let status = Command::new(std::env::current_exe().expect("test executable"))
        .args([
            "--exact",
            "tests::footprint_launch_passes_its_scratch_tmpdir_to_the_app",
        ])
        .env(CHILD, "1")
        .env(ARGS, &args)
        .env("TMPDIR", &temp)
        .env(
            "PATH",
            format!("{}:{}", bin.display(), std::env::var("PATH").expect("PATH")),
        )
        .status()
        .expect("run fixture");
    assert!(status.success());
    let child_tmpdir = fs::read_to_string(args).expect("captured app environment");
    assert_eq!(child_tmpdir, temp.to_string_lossy());
}

#[test]
fn footprint_growth_limit_allows_twenty_percent_but_rejects_more() {
    assert!(within_growth_limit(320.4, 267));
    assert!(!within_growth_limit(320.5, 267));
}
