use hull_core::{AwayIntervalId, CommandId, PresenceMode, SetPresenceInput};
use serde_json::{Value, json};

use super::{CliError, DecisionReadContext, Runtime};

const BRIEFING_LIMIT: usize = 100;

pub(super) async fn set(runtime: &Runtime, mode: PresenceMode) -> Result<Value, CliError> {
    let current = runtime.away_policy().await?;
    let interval = match (current.mode, mode) {
        (PresenceMode::Present, PresenceMode::Away) => Some(AwayIntervalId::new()),
        (PresenceMode::Away, PresenceMode::Present) => {
            Some(current.active_interval.ok_or_else(|| {
                CliError("cannot return to Present because no active Away interval exists".into())
            })?)
        }
        (PresenceMode::Away, PresenceMode::Away) => current.active_interval,
        (PresenceMode::Present, PresenceMode::Present) => None,
    };
    let receipt = runtime
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: hull_core::Actor::User,
            expected_revision: current.revision,
            mode,
            interval,
        })
        .await?;
    let policy = runtime.away_policy().await?;
    Ok(json!({"policy": policy, "receipt": receipt}))
}

pub(super) async fn briefing(
    runtime: &Runtime,
    project: hull_core::ProjectId,
) -> Result<Value, CliError> {
    let policy = runtime.away_policy().await?;
    let interval = policy.active_interval.ok_or_else(|| {
        CliError(
            "briefing requires an active Away interval; run `hull presence set away` first".into(),
        )
    })?;
    let context = DecisionReadContext::for_local_user(vec![project])?;
    let page = runtime
        .briefing_page(&context, interval, None, BRIEFING_LIMIT)
        .await?;
    serde_json::to_value(page)
        .map_err(|error| CliError(format!("could not encode briefing: {error}")))
}
