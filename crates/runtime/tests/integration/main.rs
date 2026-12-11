#![cfg(test)]
#![deny(clippy::disallowed_methods)]

mod add_project;
mod automatic_answer_continuation;
mod away_bridge;
mod cancel_partial;
mod code_mode_cancel;
mod command_preparation;
mod decision_continuation;
mod file_tool_acceptance;
mod hook_diagnostics;
mod host_commands;
mod host_hooks;
mod hull_lead_acceptance;
mod idle_restart;
#[cfg(unix)]
mod login_environment;
mod mcp_cleanup_unknown;
mod mcp_stdio_acceptance;
mod model_restart;
mod process_tool_acceptance;
mod profile_cadence;
mod profile_context;
mod profile_correction;
mod profile_shutdown;
mod project_creation;
mod project_folders;
mod project_roster_acceptance;
mod route_fallback;
mod routine_work_acceptance;
mod seat_view_facade;
#[cfg(unix)]
mod seat_worktrees;
mod send_message_self;
#[cfg(target_os = "macos")]
mod setup_transfer;
mod shared_todo;
mod shell_output;
mod skill_management;
mod stop_team;
mod task_result_pages;
mod user_profile;
mod user_profile_limits;
mod web_host_parity;
mod work_continuation;
mod work_evidence;
mod worker_journey;

/// Waits for a condition owned by another process (a marker file, a log line) to become true.
/// Subprocess readiness has no in-process event to await, so this is the one poll in this crate;
/// the deadline turns a missing signal into a named failure instead of a hung test.
pub(crate) async fn eventually(
    timeout: std::time::Duration,
    what: &str,
    condition: impl FnMut() -> bool,
) {
    assert!(eventually_result(timeout, condition).await, "{what}");
}

#[expect(
    clippy::disallowed_methods,
    reason = "Subprocess readiness has no in-process signal; this is the single bounded polling helper."
)]
pub(crate) async fn eventually_result(
    timeout: std::time::Duration,
    mut condition: impl FnMut() -> bool,
) -> bool {
    let wait = async {
        while !condition() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(timeout, wait).await.is_ok()
}

async fn fixture_shell_environment(home: &std::path::Path) -> hull_runtime::ShellEnvironment {
    #[cfg(unix)]
    let (shell, inherited) = (
        std::path::PathBuf::from("/bin/sh"),
        vec![("HOME".into(), home.as_os_str().to_owned())],
    );
    #[cfg(windows)]
    let (shell, inherited) = {
        let (shell, mut inherited) = hull_runtime::startup_shell_inputs();
        inherited.retain(|(name, _)| !name.eq_ignore_ascii_case("USERPROFILE"));
        inherited.push(("USERPROFILE".into(), home.as_os_str().to_owned()));
        (shell.expect("native startup shell"), inherited)
    };
    hull_runtime::capture_login_shell_environment(
        &shell,
        inherited,
        tokio_util::sync::CancellationToken::new(),
    )
    .await
    .unwrap()
}

#[cfg(windows)]
fn open_fixture_process(pid: u32) -> std::os::windows::io::OwnedHandle {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE};

    // SAFETY: the PID was read from the freshly launched fixture and this opens a wait-only handle.
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    assert!(
        !handle.is_null(),
        "could not open fixture process: {}",
        std::io::Error::last_os_error()
    );
    // SAFETY: OpenProcess returned a new non-null handle owned by this test.
    unsafe { OwnedHandle::from_raw_handle(handle) }
}

#[cfg(windows)]
fn fixture_process_has_exited(process: &std::os::windows::io::OwnedHandle) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::{
        Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::Threading::WaitForSingleObject,
    };

    // SAFETY: the owned process handle remains open, and a zero timeout never blocks.
    match unsafe { WaitForSingleObject(process.as_raw_handle(), 0) } {
        WAIT_OBJECT_0 => true,
        WAIT_TIMEOUT => false,
        _ => panic!(
            "could not wait for fixture process: {}",
            std::io::Error::last_os_error()
        ),
    }
}
