#![cfg(test)]
#![deny(clippy::disallowed_methods)]

use hull_runtime::testing::shell_fixture;

mod add_project;
mod automatic_answer_continuation;
mod cancel_partial;
mod code_mode_cancel;
mod decision_continuation;
mod file_tool_acceptance;
mod host_commands;
mod host_hooks;
mod hull_lead_acceptance;
mod idle_restart;
mod image_inputs;
#[cfg(unix)]
mod login_environment;
mod mcp_cleanup_unknown;
mod mcp_stdio_acceptance;
mod model_restart;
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
#[cfg(unix)]
mod shell_output;
#[cfg(unix)]
mod shell_process_acceptance;
mod skill_management;
mod stop_team;
mod task_result_pages;
mod user_profile;
mod work_continuation;
mod work_evidence;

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

/// Hands every saved result and answer to its seat, as the app's scheduler does from launch, and
/// waits for those turns to end.
pub(crate) async fn deliver_saved(root: &std::path::Path, runtime: &hull_runtime::Runtime) {
    let contexts = std::sync::Arc::new(hull_runtime::ProjectRuntimeContexts::new(
        Some(root.to_owned()),
        runtime.clone(),
    ));
    let mut changes = runtime.subscribe_changes();
    runtime.start_routine_scheduler(Some(&contexts)).unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while runtime.has_outstanding_work() {
            changes.recv().await.unwrap();
        }
    })
    .await
    .expect("the saved message reaches its seat");
}

/// The summary of a keyless route that is ready to use, so a seat can start on it.
pub(crate) fn signed_in(id: &str) -> hull_runtime::ConfiguredRouteSummary {
    hull_runtime::ConfiguredRouteSummary {
        id: hull_providers::RouteId::from(id),
        provider_id: "scripted".into(),
        model: id.into(),
        hidden_models: Vec::new(),
        provider_name: "Scripted",
        oauth_provider: None,
        allows_keyless: true,
        has_credential_metadata: false,
        supports_effort: true,
    }
}

/// A user text message to `seat` for `run`, with no work attached and no output limit.
pub(crate) fn chat_input(
    seat: hull_core::SeatId,
    run: hull_core::RunId,
    text: &str,
) -> hull_runtime::DeliverSeatMessageInput {
    hull_runtime::DeliverSeatMessageInput {
        steer_busy: false,
        seat,
        message: hull_core::Message::from_text(hull_core::Role::User, text.to_owned()),
        execution: hull_runtime::SeatMessageExecution {
            run,
            work: None,
            max_output_tokens: None,
        },
    }
}

/// Sends a chat message to `seat` and waits until its run finishes successfully.
pub(crate) async fn tell_seat(
    runtime: &hull_runtime::Runtime,
    seat: hull_core::SeatId,
    run: hull_core::RunId,
    text: &str,
) {
    runtime
        .send_to_seat(chat_input(seat, run, text))
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
}

/// One route on `model` served by `adapter`, registered as the provider named `provider`.
pub(crate) fn scripted_registry(
    route: impl Into<hull_providers::RouteId>,
    provider: &str,
    model: &str,
    adapter: std::sync::Arc<dyn hull_providers::Provider>,
) -> (
    Vec<hull_providers::Route>,
    Vec<hull_runtime::ProviderRegistration>,
) {
    let id = hull_providers::ProviderId::from(provider);
    (
        vec![hull_providers::Route::new(
            route.into(),
            id.clone(),
            "https://example.invalid",
            model,
            None,
        )],
        vec![hull_runtime::ProviderRegistration {
            id,
            name: provider.to_owned(),
            adapter,
        }],
    )
}

/// Switches the user to Away from the current policy revision, acting as `actor`.
pub(crate) async fn set_away(runtime: &hull_runtime::Runtime, actor: hull_core::Actor) {
    let policy = runtime.away_policy().await.unwrap();
    runtime
        .set_presence(hull_core::SetPresenceInput {
            actor,
            expected_revision: policy.revision,
            mode: hull_core::PresenceMode::Away,
            interval: Some(hull_core::AwayIntervalId::new()),
        })
        .await
        .unwrap();
}

/// The seat of `project`'s default lead, created on first use.
pub(crate) async fn default_lead(
    runtime: &hull_runtime::Runtime,
    project: hull_core::ProjectId,
) -> hull_core::SeatId {
    runtime
        .ensure_default_project_lead(project)
        .await
        .unwrap()
        .designation
        .seat
        .unwrap()
}
