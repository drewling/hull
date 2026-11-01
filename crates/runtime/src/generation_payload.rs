use crate::project_operation::ProjectOperationOwner;
use crate::{RouteRegistry, RuntimeError, ToolDispatchMode, UserModelRewriteDispatchPin};
use hull_core::{AttemptId, ContentHash, Message, RunId, Scope, SeatId, SourceRevision, TaskId};
use hull_providers::{ProviderEffort, RouteId};
use hull_store::{
    GeneratePayloadHashV1, HeldGenerateAdmission, SeatMessageAdmissionInput, SeatModelAdmission,
    WakeGenerateAdmission,
};

pub(super) struct GenerateInnerInput {
    pub(super) command_id: hull_core::CommandId,
    pub(super) run: RunId,
    pub(super) attempt: AttemptId,
    pub(super) task: TaskId,
    pub(super) scope: Scope,
    pub(super) owner: SeatId,
    pub(super) route_id: RouteId,
    pub(super) route_source: SourceRevision,
    pub(super) messages: Vec<Message>,
    pub(super) portable_instruction_source: Option<SourceRevision>,
    pub(super) max_output_tokens: Option<u32>,
    pub(super) effort: Option<ProviderEffort>,
    pub(super) retry_interrupted: bool,
    pub(super) safe_blocked_resume: bool,
    pub(super) decision_retry: Option<hull_store::InterruptedRunDecisionLink>,
    pub(super) route_plan: Option<Vec<(AttemptId, RouteId)>>,
    pub(super) held_submission: Option<HeldGenerateAdmission>,
    pub(super) wake_admission: Option<WakeGenerateAdmission>,
    pub(super) tool_dispatch: ToolDispatchMode,
    pub(super) rewrite_pin: Option<UserModelRewriteDispatchPin>,
    pub(super) seat_message: Option<SeatMessageAdmissionInput>,
    pub(super) operation: Option<ProjectOperationOwner>,
    pub(super) route_registry: Option<RouteRegistry>,
    pub(super) use_seat_model_selection: bool,
    pub(super) seat_model_admission: Option<SeatModelAdmission>,
}

pub(super) fn encode(input: &GenerateInnerInput) -> Result<Vec<u8>, RuntimeError> {
    if input.safe_blocked_resume
        && (!input.retry_interrupted
            || input.decision_retry.is_some()
            || input.route_plan.is_some()
            || input.held_submission.is_some()
            || input.wake_admission.is_some()
            || input.seat_message.is_some()
            || input.use_seat_model_selection
            || input.tool_dispatch == ToolDispatchMode::Disabled)
    {
        return Err(RuntimeError::InvalidRouteSet);
    }
    if input.safe_blocked_resume {
        return encode_blocked_resume_payload(
            &input.messages,
            input.max_output_tokens,
            input.effort,
        );
    }
    if let Some(pin) = input.decision_retry.as_ref() {
        if !input.retry_interrupted
            || pin.run != input.run
            || input.route_plan.is_some()
            || input.seat_message.is_some()
            || input.held_submission.is_some()
            || input.wake_admission.is_some()
            || input.use_seat_model_selection
        {
            return Err(RuntimeError::InvalidRouteSet);
        }
        return encode_decision_retry(
            input.scope.project(),
            pin,
            input.attempt,
            &input.messages,
            input.max_output_tokens,
            input.effort,
        );
    }
    if input.seat_message.is_some()
        && (input.retry_interrupted
            || input.held_submission.is_some()
            || input.wake_admission.is_some()
            || input.route_plan.is_some()
            || input.tool_dispatch == ToolDispatchMode::Disabled)
    {
        return Err(RuntimeError::InvalidRouteSet);
    }
    if input.tool_dispatch == ToolDispatchMode::Disabled
        && (input.wake_admission.is_some()
            || input.held_submission.is_some()
            || input.route_plan.is_some())
    {
        return Err(RuntimeError::InvalidRouteSet);
    }
    if input.use_seat_model_selection
        && (input.retry_interrupted
            || input.seat_message.is_some()
            || input.held_submission.is_some()
            || input.route_plan.is_some())
    {
        return Err(RuntimeError::InvalidRouteSet);
    }
    let payload = if input.use_seat_model_selection {
        encode_seat_model_selection(input)
    } else if let Some(seat_message) = input.seat_message.as_ref() {
        encode_seat_message(input, seat_message)
    } else if input.tool_dispatch == ToolDispatchMode::Disabled {
        encode_text_only(input)
    } else if let Some(wake) = input.wake_admission.as_ref() {
        encode_wake(input, wake)
    } else if let Some(held) = input.held_submission.as_ref() {
        if input.route_plan.is_some() {
            return Err(RuntimeError::InvalidRouteSet);
        }
        encode_held(input, held)
    } else if let Some(routes) = input.route_plan.as_deref() {
        encode_routes(input, routes)
    } else if let Some(effort) = input.effort {
        encode_with_effort(input, effort)
    } else {
        encode_legacy(input)
    };
    let payload = payload.map_err(RuntimeError::CommandPayloadEncodingCause)?;
    Ok(payload)
}

pub(super) fn blocked_resume_payload_hash(
    messages: &[Message],
    max_output_tokens: Option<u32>,
    effort: Option<ProviderEffort>,
) -> Result<GeneratePayloadHashV1, RuntimeError> {
    let payload = encode_blocked_resume_payload(messages, max_output_tokens, effort)?;
    Ok(GeneratePayloadHashV1(ContentHash::sha256(&payload)))
}

fn encode_blocked_resume_payload(
    messages: &[Message],
    max_output_tokens: Option<u32>,
    effort: Option<ProviderEffort>,
) -> Result<Vec<u8>, RuntimeError> {
    serde_json::to_vec(&(
        "resume_blocked_generate_v1",
        messages,
        max_output_tokens,
        effort.map(ProviderEffort::as_str),
    ))
    .map_err(RuntimeError::CommandPayloadEncodingCause)
}

pub(super) fn encode_decision_retry(
    project: hull_core::ProjectId,
    pin: &hull_store::InterruptedRunDecisionLink,
    attempt: AttemptId,
    messages: &[Message],
    max_output_tokens: Option<u32>,
    effort: Option<ProviderEffort>,
) -> Result<Vec<u8>, RuntimeError> {
    serde_json::to_vec(&(
        "retry_decision_v1",
        project,
        pin,
        attempt,
        messages,
        max_output_tokens,
        effort.map(ProviderEffort::as_str),
    ))
    .map_err(RuntimeError::CommandPayloadEncodingCause)
}

fn encode_seat_model_selection(input: &GenerateInnerInput) -> serde_json::Result<Vec<u8>> {
    if let Some(wake) = input.wake_admission.as_ref() {
        serde_json::to_vec(&(
            "dispatch_wake_with_seat_model_v1",
            wake,
            input.run,
            input.attempt,
            input.task,
            &input.scope,
            input.owner,
            &input.messages,
            input.max_output_tokens,
            input.effort.map(ProviderEffort::as_str),
        ))
    } else {
        serde_json::to_vec(&(
            "generate_with_seat_model_v1",
            input.run,
            input.attempt,
            input.task,
            &input.scope,
            input.owner,
            &input.messages,
            input.max_output_tokens,
            input.effort.map(ProviderEffort::as_str),
        ))
    }
}

fn encode_seat_message(
    input: &GenerateInnerInput,
    seat_message: &SeatMessageAdmissionInput,
) -> serde_json::Result<Vec<u8>> {
    serde_json::to_vec(&(
        "deliver_seat_message_v1",
        input.run,
        input.attempt,
        input.task,
        &input.scope,
        input.owner,
        input.route_id.as_str(),
        &input.route_source,
        &input.messages,
        input.max_output_tokens,
        seat_message,
    ))
}

fn encode_text_only(input: &GenerateInnerInput) -> serde_json::Result<Vec<u8>> {
    serde_json::to_vec(&(
        "generate_text_only_v1",
        input.run,
        input.attempt,
        input.task,
        &input.scope,
        input.owner,
        input.route_id.as_str(),
        &input.route_source,
        &input.messages,
        input.max_output_tokens,
        input.effort.map(ProviderEffort::as_str),
    ))
}

fn encode_wake(
    input: &GenerateInnerInput,
    wake: &WakeGenerateAdmission,
) -> serde_json::Result<Vec<u8>> {
    serde_json::to_vec(&(
        "dispatch_wake_v1",
        wake,
        input.run,
        input.attempt,
        input.task,
        &input.scope,
        input.owner,
        input.route_id.as_str(),
        &input.route_source,
        &input.messages,
        input.max_output_tokens,
    ))
}

fn encode_held(
    input: &GenerateInnerInput,
    held: &HeldGenerateAdmission,
) -> serde_json::Result<Vec<u8>> {
    serde_json::to_vec(&(
        "submit_held_delivery_v1",
        held,
        input.run,
        input.attempt,
        input.task,
        &input.scope,
        input.owner,
        input.route_id.as_str(),
        &input.route_source,
        &input.messages,
        input.max_output_tokens,
    ))
}

fn encode_routes(
    input: &GenerateInnerInput,
    routes: &[(AttemptId, RouteId)],
) -> serde_json::Result<Vec<u8>> {
    let route_hash = route_plan_hash(routes);
    serde_json::to_vec(&(
        "generate_routes_v1",
        &route_hash,
        input.run,
        input.task,
        &input.scope,
        input.owner,
        &input.route_source,
        &input.messages,
        input.max_output_tokens,
    ))
}

fn encode_with_effort(
    input: &GenerateInnerInput,
    effort: ProviderEffort,
) -> serde_json::Result<Vec<u8>> {
    serde_json::to_vec(&(
        "generate_with_effort_v1",
        input.run,
        input.attempt,
        input.task,
        &input.scope,
        input.owner,
        input.route_id.as_str(),
        &input.route_source,
        &input.messages,
        input.max_output_tokens,
        effort.as_str(),
    ))
}

fn encode_legacy(input: &GenerateInnerInput) -> serde_json::Result<Vec<u8>> {
    // Keep the legacy Generate payload tuple byte-for-byte stable for replay compatibility.
    serde_json::to_vec(&(
        input.run,
        input.attempt,
        input.task,
        &input.scope,
        input.owner,
        input.route_id.as_str(),
        &input.route_source,
        &input.messages,
        input.max_output_tokens,
    ))
}

pub(crate) fn route_plan_hash(routes: &[(AttemptId, RouteId)]) -> Vec<(String, String)> {
    routes
        .iter()
        .map(|(attempt, route)| (attempt.to_string(), route.as_str().to_owned()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{ContentBlock, ContentHash, MessageId, ProjectRelativePath, Role};

    #[test]
    fn payload_encoding_error_retains_source_and_public_message() {
        let cause = serde_json::from_str::<serde_json::Value>("{").unwrap_err();
        let error = RuntimeError::CommandPayloadEncodingCause(cause);

        assert_eq!(
            error.to_string(),
            "Generate command payload could not be encoded"
        );
        assert!(std::error::Error::source(&error).is_some());
    }

    #[test]
    fn route_plan_hash_preserves_attempt_order_and_route_values() {
        let first_attempt = AttemptId::new();
        let second_attempt = AttemptId::new();
        let first_route = RouteId::from("first-route");
        let second_route = RouteId::from("second-route");
        let routes = vec![
            (first_attempt, first_route.clone()),
            (second_attempt, second_route.clone()),
        ];

        assert_eq!(
            route_plan_hash(&routes),
            vec![
                (first_attempt.to_string(), first_route.as_str().to_owned()),
                (second_attempt.to_string(), second_route.as_str().to_owned()),
            ]
        );
    }

    #[test]
    fn legacy_payload_shape_is_stable_and_blocked_resume_hash_uses_user_inputs() {
        let project = hull_core::ProjectId::new();
        let mut input = GenerateInnerInput {
            command_id: hull_core::CommandId::new(),
            run: RunId::new(),
            attempt: AttemptId::new(),
            task: TaskId::new(),
            scope: Scope::new(project, None, None).unwrap(),
            owner: SeatId::new(),
            route_id: RouteId::from("route"),
            route_source: SourceRevision::new(
                ProjectRelativePath::new("routes.toml").unwrap(),
                ContentHash::sha256(b"route config"),
            ),
            messages: vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "hi".to_owned(),
                }],
            )],
            portable_instruction_source: None,
            max_output_tokens: Some(128),
            effort: None,
            decision_retry: None,
            retry_interrupted: false,
            safe_blocked_resume: false,
            route_plan: None,
            held_submission: None,
            wake_admission: None,
            tool_dispatch: ToolDispatchMode::Enabled,
            rewrite_pin: None,
            seat_message: None,
            operation: None,
            route_registry: None,
            use_seat_model_selection: false,
            seat_model_admission: None,
        };
        let expected = serde_json::to_vec(&(
            &input.run,
            &input.attempt,
            &input.task,
            &input.scope,
            input.owner,
            input.route_id.as_str(),
            &input.route_source,
            &input.messages,
            input.max_output_tokens,
        ))
        .unwrap();

        assert_eq!(encode(&input).unwrap(), expected);

        input.retry_interrupted = true;
        input.safe_blocked_resume = true;
        let safe_resume = encode(&input).unwrap();
        assert_ne!(safe_resume, expected);
        let expected_safe_resume = serde_json::to_vec(&(
            "resume_blocked_generate_v1",
            &input.messages,
            input.max_output_tokens,
            input.effort.map(ProviderEffort::as_str),
        ))
        .unwrap();
        assert_eq!(safe_resume, expected_safe_resume);
        let safe_hash =
            blocked_resume_payload_hash(&input.messages, input.max_output_tokens, input.effort)
                .unwrap();
        input.route_id = RouteId::from("changed-route");
        input.run = RunId::new();
        input.attempt = AttemptId::new();
        assert_eq!(
            blocked_resume_payload_hash(&input.messages, input.max_output_tokens, input.effort,)
                .unwrap(),
            safe_hash
        );
    }
}
