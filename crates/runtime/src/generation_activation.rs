use crate::{
    ActiveRun, DEFAULT_SEAT_SYSTEM_PROMPT, ProviderRegistration, Route, RunAdmitted, Runtime,
    ToolDispatchMode, generation_admission::PreparedGenerationAdmission,
    generation_payload::GenerateInnerInput, generation_setup::PreparedGenerationRoutes,
};
use hull_core::{
    AttemptId, ContentBlock, Message, MessageId, Role, RunContext, RunId, Scope, SeatId,
};
use hull_providers::ProviderEffort;
use hull_store::GenerateAdmission;
use tokio_util::sync::CancellationToken;

pub(super) struct GenerationActivation {
    pub(super) run: RunId,
    pub(super) attempt: AttemptId,
    pub(super) scope: Option<Scope>,
    pub(super) owner: SeatId,
    pub(super) messages: Vec<Message>,
    pub(super) max_output_tokens: Option<u32>,
    pub(super) effort: Option<ProviderEffort>,
    pub(super) tool_dispatch: ToolDispatchMode,
    pub(super) has_tools: bool,
    pub(super) route: Route,
    pub(super) provider: ProviderRegistration,
    pub(super) fallbacks: std::vec::IntoIter<(Route, ProviderRegistration)>,
    pub(super) context: RunContext,
    pub(super) transcript_history: Vec<Message>,
    pub(super) prior_chat_history: Vec<Message>,
    pub(super) prior_transcript_sequence: u64,
    pub(super) default_system_message: Message,
    pub(super) cancellation: CancellationToken,
}

#[expect(
    clippy::too_many_lines,
    reason = "Admission, event publication, and active-run handoff must stay ordered."
)]
pub(super) fn activate_prepared(
    runtime: &Runtime,
    prepared: PreparedGenerationAdmission,
    active_run: &ActiveRun,
) -> Box<GenerationActivation> {
    let PreparedGenerationAdmission {
        input,
        routes: prepared_routes,
        admission,
        transcript_history,
        prior_chat_history,
        prior_transcript_sequence,
    } = prepared;
    let GenerateInnerInput {
        run,
        work,
        owner,
        messages,
        max_output_tokens,
        effort,
        tool_dispatch,
        admission_receipt,
        ..
    } = input;
    let scope = work.map(|(scope, _)| scope);
    let task = work.map(|(_, task)| task);
    let PreparedGenerationRoutes {
        route,
        has_tools,
        provider,
        fallbacks,
        ..
    } = prepared_routes;
    let GenerateAdmission { context } = admission;
    let default_system_message = default_system_message(if scope.is_some() {
        DEFAULT_SEAT_SYSTEM_PROMPT
    } else {
        crate::tools::host::HULL_LEAD_PROMPT
    });
    let attempt = AttemptId::FIRST;
    runtime.inner.tool_activity.set_attempt(run, attempt);
    // A recipient can cancel immediately after this notification.
    let admitted = RunAdmitted {
        project: scope.as_ref().map(Scope::project),
        task,
        run,
        attempt,
        owner,
    };
    if let Some(receipt) = admission_receipt {
        // A dropped observer must not affect the admitted run.
        let _send_result = receipt.send(admitted);
    }
    drop(runtime.inner.admitted.send(admitted));

    Box::new(GenerationActivation {
        run,
        attempt,
        scope,
        owner,
        messages,
        max_output_tokens,
        effort,
        tool_dispatch,
        has_tools,
        route,
        provider,
        fallbacks,
        context,
        transcript_history,
        prior_chat_history,
        prior_transcript_sequence,
        default_system_message,
        cancellation: active_run.cancellation.clone(),
    })
}

fn default_system_message(prompt: &str) -> Message {
    Message::new(
        MessageId::new(),
        Role::System,
        vec![ContentBlock::Text {
            text: prompt.to_owned(),
        }],
    )
}

/// Returns whether a message is Runtime's built-in seat system prompt.
#[must_use]
pub fn is_default_seat_system_message(message: &Message) -> bool {
    is_single_text_system_message(message, DEFAULT_SEAT_SYSTEM_PROMPT)
        || is_single_text_system_message(message, crate::tools::host::HULL_LEAD_PROMPT)
}

fn is_single_text_system_message(message: &Message, expected_text: &str) -> bool {
    message.role() == Role::System
        && matches!(message.content(), [ContentBlock::Text { text }] if text == expected_text)
}

pub(super) fn transcript_without_builtin_prompt(transcript_history: &[Message]) -> Vec<Message> {
    transcript_history
        .iter()
        .filter(|message| !is_default_seat_system_message(message))
        .filter(|message| !crate::prompt_context::is_instruction_warning(message))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests;
