use hull_core::{AwayIntervalId, BriefingCursor, CommandId, PresenceMode, SetPresenceInput};
use serde_json::{Value, json};

use super::{CliError, DecisionReadContext, Runtime};

const BRIEFING_LIMIT: usize = 100;

pub(super) async fn set(runtime: &Runtime, mode: PresenceMode) -> Result<Value, CliError> {
    let current = runtime.away_policy().await?;
    let interval = interval_for_transition(&current, mode)?;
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

fn interval_for_transition(
    current: &hull_core::AwayPolicy,
    mode: PresenceMode,
) -> Result<Option<AwayIntervalId>, CliError> {
    match (current.mode, mode) {
        (PresenceMode::Present, PresenceMode::Away) => Ok(Some(AwayIntervalId::new())),
        (PresenceMode::Away, PresenceMode::Present) => {
            current.active_interval.map(Some).ok_or_else(|| {
                CliError(
                    "Could not confirm Away status. Reopen Hull and check the current status."
                        .into(),
                )
            })
        }
        (PresenceMode::Away, PresenceMode::Away) => Ok(current.active_interval),
        (PresenceMode::Present, PresenceMode::Present) => Ok(None),
    }
}

pub(super) async fn briefing(
    runtime: &Runtime,
    project: hull_core::ProjectId,
    cursor: Option<&str>,
) -> Result<Value, CliError> {
    let policy = runtime.away_policy().await?;
    let interval = match policy.mode {
        PresenceMode::Away => policy.active_interval.ok_or_else(|| {
            CliError(
                "briefing requires an active Away interval; run `hull presence set away` first"
                    .into(),
            )
        })?,
        PresenceMode::Present => runtime
            .latest_returned_away_interval()
            .await?
            .map(|interval| interval.id)
            .ok_or_else(|| {
                CliError("No completed Away interval is available for a briefing yet.".into())
            })?,
    };
    let context = DecisionReadContext::for_local_user(vec![project])?;
    let page = runtime
        .briefing_page(
            &context,
            interval,
            cursor.map(|value| BriefingCursor::from_encoded(value.to_owned())),
            BRIEFING_LIMIT,
        )
        .await?;
    let mut output = serde_json::to_value(page)
        .map_err(|error| CliError(format!("could not encode briefing: {error}")))?;
    output
        .as_object_mut()
        .ok_or_else(|| CliError("encoded briefing must be a JSON object".into()))?
        .insert("page_limit".into(), json!(BRIEFING_LIMIT));
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::interval_for_transition;
    use hull_core::{AwayIntervalId, AwayPolicy, PresenceMode};

    #[test]
    fn returning_present_without_an_active_interval_fails_closed() {
        let inconsistent = AwayPolicy {
            mode: PresenceMode::Away,
            active_interval: None,
            ..AwayPolicy::default()
        };
        let error = interval_for_transition(&inconsistent, PresenceMode::Present).unwrap_err();
        assert_eq!(
            error.0,
            "Could not confirm Away status. Reopen Hull and check the current status."
        );
    }

    #[test]
    fn away_to_away_reuses_the_interval_instead_of_starting_another() {
        let interval = AwayIntervalId::new();
        let current = AwayPolicy {
            mode: PresenceMode::Away,
            active_interval: Some(interval),
            ..AwayPolicy::default()
        };
        assert_eq!(
            interval_for_transition(&current, PresenceMode::Away).unwrap(),
            Some(interval)
        );
    }
}
