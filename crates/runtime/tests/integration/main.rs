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
mod prompt_hook_attachments;
mod route_fallback;
mod routine_work_acceptance;
mod seat_view_facade;
mod seat_worktrees;
mod send_message_self;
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
#[expect(
    clippy::disallowed_methods,
    reason = "Subprocess readiness has no in-process signal; this is the single bounded polling helper."
)]
pub(crate) async fn eventually(
    timeout: std::time::Duration,
    what: &str,
    mut condition: impl FnMut() -> bool,
) {
    let wait = async {
        while !condition() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    };
    assert!(tokio::time::timeout(timeout, wait).await.is_ok(), "{what}");
}
