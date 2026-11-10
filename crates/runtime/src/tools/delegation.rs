use crate::{
    CommandId, ContentBlock, CreateWorkInput, Runtime, RuntimeError, ToolExecutionContext,
};
use hull_core::{
    Message, MessageId, MissionId, QueueItemId, Role, Scope, SeatId, SliceId, TaskId, ToolCall,
    ToolOutcome, WakeId,
};
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DelegateWorkArguments {
    title: String,
    outcome: String,
    done_condition: String,
    instruction: String,
    owner: hull_core::SeatId,
    mission: Option<MissionId>,
    slice: Option<SliceId>,
}

pub(crate) async fn delegate_work(
    runtime: &Runtime,
    context: ToolExecutionContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: "work delegation was admitted but did not start".into(),
        };
    }
    let arguments = match parse_arguments(call.arguments().clone()) {
        Ok(arguments) => arguments,
        Err(outcome) => return outcome,
    };
    let project = context.run.scope.project();
    let Ok(scope) = Scope::new(project, arguments.mission, arguments.slice) else {
        return invalid_arguments(
            "mission",
            "is invalid for the selected slice",
            "the mission that contains the slice, or set `slice` to null",
        );
    };
    let call_uuid = call.id().as_uuid();
    let task = TaskId::from_uuid(call_uuid);
    let command_id = CommandId::from_uuid(call_uuid);
    let obligation = QueueItemId::from_uuid(call_uuid);
    let message = Message::new(
        MessageId::from_uuid(call_uuid),
        Role::User,
        vec![ContentBlock::Text {
            text: arguments.instruction,
        }],
    );
    match runtime
        .create_project_lead_work(
            CreateWorkInput {
                command_id,
                task,
                scope,
                title: arguments.title,
                outcome: arguments.outcome,
                done_condition: arguments.done_condition,
                first_obligation: obligation,
                owner: arguments.owner,
                source_revision: None,
            },
            vec![message],
            context.run.run,
            context.run.owner,
            WakeId::from_uuid(call_uuid),
        )
        .await
    {
        Ok(()) => ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: format!("Delegated work {task} to seat {}.", arguments.owner),
            }],
        },
        Err(error) => command_failure(error),
    }
}

fn parse_arguments(value: serde_json::Value) -> Result<DelegateWorkArguments, ToolOutcome> {
    const FIELDS: [(&str, &str); 7] = [
        ("title", "a string containing the work title"),
        ("outcome", "a string describing the intended result"),
        (
            "done_condition",
            "a string describing when the work is complete",
        ),
        (
            "instruction",
            "a non-empty string with the instructions the worker should follow",
        ),
        (
            "owner",
            "the ID of an existing seat in this project as a string",
        ),
        (
            "mission",
            "a valid mission ID string, or null when no mission scope is needed",
        ),
        (
            "slice",
            "a valid slice ID string, or null when no slice scope is needed",
        ),
    ];
    let Some(object) = value.as_object() else {
        return Err(invalid_arguments(
            "arguments",
            "must be an object",
            "an object containing all seven required fields",
        ));
    };

    for (field, expected) in FIELDS {
        if !object.contains_key(field) {
            return Err(invalid_arguments(field, "is missing", expected));
        }
    }
    if object
        .keys()
        .any(|field| !FIELDS.iter().any(|(known, _)| known == field))
    {
        return Err(invalid_arguments(
            "arguments",
            "contains an unsupported field",
            "only title, outcome, done_condition, instruction, owner, mission, and slice",
        ));
    }

    for (field, expected) in &FIELDS[..4] {
        let Some(text) = object.get(*field).and_then(serde_json::Value::as_str) else {
            return Err(invalid_arguments(field, "is invalid", expected));
        };
        if *field == "instruction" && text.trim().is_empty() {
            return Err(invalid_arguments(field, "is invalid", expected));
        }
    }

    let owner = &object["owner"];
    if !owner.is_string() || serde_json::from_value::<SeatId>(owner.clone()).is_err() {
        return Err(invalid_arguments("owner", "is invalid", FIELDS[4].1));
    }
    let mission = &object["mission"];
    if !mission.is_null() && serde_json::from_value::<MissionId>(mission.clone()).is_err() {
        return Err(invalid_arguments("mission", "is invalid", FIELDS[5].1));
    }
    let slice = &object["slice"];
    if !slice.is_null() && serde_json::from_value::<SliceId>(slice.clone()).is_err() {
        return Err(invalid_arguments("slice", "is invalid", FIELDS[6].1));
    }

    serde_json::from_value(value).map_err(|_| {
        invalid_arguments(
            "arguments",
            "are invalid",
            "all seven required fields with the documented values",
        )
    })
}

fn invalid_arguments(field: &str, problem: &str, expected: &str) -> ToolOutcome {
    ToolOutcome::Error {
        code: "invalid_delegation".into(),
        message: format!("Delegation field `{field}` {problem}. Send {expected}."),
    }
}

fn command_failure(error: RuntimeError) -> ToolOutcome {
    match error {
        RuntimeError::Store(error)
            if !matches!(
                error,
                crate::StoreError::Sqlite(_)
                    | crate::StoreError::Io(_)
                    | crate::StoreError::Serialization(_)
                    | crate::StoreError::Poisoned
                    | crate::StoreError::Caused { .. }
            ) =>
        {
            ToolOutcome::Error {
                code: "delegation_rejected".into(),
                message: "delegation was rejected; verify the project seat and work scope".into(),
            }
        }
        _ => ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: "delegation outcome is uncertain; read project work before retrying".into(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::parse_arguments;
    use hull_core::ToolOutcome;

    #[test]
    fn invalid_delegation_result_names_the_missing_field_and_expected_value() {
        let Err(outcome) = parse_arguments(serde_json::json!({ "title": "Example work" })) else {
            panic!("missing delegation fields must be rejected");
        };

        let ToolOutcome::Error { code, message } = outcome else {
            panic!("invalid delegation arguments must return a tool error");
        };
        assert_eq!(code, "invalid_delegation");
        assert_eq!(
            message,
            "Delegation field `outcome` is missing. Send a string describing the intended result."
        );
    }
}
