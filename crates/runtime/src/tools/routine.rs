use crate::{
    CommandId, ContentBlock, CreateRoutineInput, Runtime, ToolExecutionContext, ToolOutcome,
};
use hull_core::{
    MessageId, MissedRunPolicy, PausedRange, PinnedRoutineWork, Recurrence, RoutineDefinition,
    RoutineId, RoutineRevision, Scope, SeatId, Timestamp, ValidatedZone,
};
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateRoutineArguments {
    title: String,
    instruction: String,
    target: SeatId,
    schedule_kind: String,
    at: Option<String>,
    time: Option<String>,
    timezone: Option<String>,
    weekdays: Option<Vec<i8>>,
}

pub(crate) async fn create_routine(
    runtime: &Runtime,
    context: ToolExecutionContext,
    call: &hull_core::ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Unknown {
            reason: "routine creation was admitted but did not start".into(),
        };
    }
    let Ok(arguments) = serde_json::from_value::<CreateRoutineArguments>(call.arguments().clone())
    else {
        return invalid_arguments();
    };
    if arguments.title.trim().is_empty() || arguments.instruction.trim().is_empty() {
        return invalid_arguments();
    }
    let Some(recurrence) = recurrence(&arguments) else {
        return invalid_arguments();
    };
    let project = context.run.scope.project();
    let Ok(scope) = Scope::new(project, None, None) else {
        return invalid_arguments();
    };
    let call_uuid = call.id().as_uuid();
    let routine = RoutineId::from_uuid(call_uuid);
    let message_id = MessageId::from_uuid(call_uuid);
    let Ok(authored) = runtime
        .author_routine_input_for_tool(project, arguments.instruction.clone(), message_id)
        .await
    else {
        return ToolOutcome::Unknown {
            reason: "routine input could not be pinned; check project routines before retrying"
                .into(),
        };
    };
    let definition = RoutineDefinition {
        id: routine,
        revision: RoutineRevision::FIRST,
        scope,
        target: arguments.target,
        work: PinnedRoutineWork {
            outcome: arguments.title,
            done_condition: "The routine's requested work is complete and verified.".into(),
            payload: authored.payload,
            source_revision: authored.source_revision,
        },
        recurrence,
        enabled: true,
        missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
        paused_ranges: Vec::<PausedRange>::new(),
        next_due: None,
    };
    let input = CreateRoutineInput {
        command_id: CommandId::from_uuid(call_uuid),
        scheduled_at: Timestamp::now(),
        definition,
    };
    match runtime
        .create_routine_for_lead(input, context.run.run, context.run.owner)
        .await
    {
        Ok(_) => ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: format!("Created routine {routine} for project {project}."),
            }],
        },
        Err(_) => ToolOutcome::Unknown {
            reason: "routine creation was not confirmed; read project routines before retrying"
                .into(),
        },
    }
}

fn recurrence(arguments: &CreateRoutineArguments) -> Option<Recurrence> {
    match arguments.schedule_kind.as_str() {
        "one_off" => {
            let at = arguments.at.as_ref()?;
            let value = serde_json::from_value(serde_json::Value::String(at.clone())).ok()?;
            Some(Recurrence::OneOff { at: value })
        }
        "daily" | "weekly" => {
            let at_local = arguments.time.as_ref()?.parse::<jiff::civil::Time>().ok()?;
            let zone = ValidatedZone::parse(arguments.timezone.as_deref()?).ok()?;
            if arguments.schedule_kind == "daily" {
                Some(Recurrence::Daily { at_local, zone })
            } else {
                let requested_days = arguments.weekdays.as_ref()?;
                if requested_days.is_empty()
                    || requested_days
                        .iter()
                        .enumerate()
                        .any(|(index, day)| requested_days[..index].contains(day))
                {
                    return None;
                }
                let weekdays = requested_days
                    .iter()
                    .map(|day| jiff::civil::Weekday::from_monday_one_offset(*day).ok())
                    .collect::<Option<Vec<_>>>()?;
                Some(Recurrence::Weekly {
                    weekdays,
                    at_local,
                    zone,
                })
            }
        }
        _ => None,
    }
}

fn invalid_arguments() -> ToolOutcome {
    ToolOutcome::Error {
        code: "invalid_routine".into(),
        message: "routine needs a title, instruction, project seat, and valid schedule".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::{CreateRoutineArguments, recurrence};

    #[test]
    fn weekly_recurrence_requires_distinct_weekdays() {
        let mut arguments = CreateRoutineArguments {
            title: "Review reports".into(),
            instruction: "Review the latest reports".into(),
            target: hull_core::SeatId::new(),
            schedule_kind: "weekly".into(),
            at: None,
            time: Some("09:30".into()),
            timezone: Some("America/Chicago".into()),
            weekdays: Some(Vec::new()),
        };
        assert!(recurrence(&arguments).is_none());

        arguments.weekdays = Some(vec![1, 1]);
        assert!(recurrence(&arguments).is_none());

        arguments.weekdays = Some(vec![1, 5]);
        assert!(recurrence(&arguments).is_some());
    }
}
