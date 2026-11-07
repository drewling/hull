use crate::{
    ContentBlock, Message, MessageId, Role, Runtime, RuntimeError, generation_activation,
    has_hook_completion, hook_runtime, hooks, latest_user_prompt,
};

pub(super) async fn prepare(
    runtime: &Runtime,
    activation: &mut generation_activation::GenerationActivation,
) -> Result<(Option<String>, Option<RuntimeError>), RuntimeError> {
    let operation_ref = activation.scope.project();
    let prior_hook_calls = hook_runtime::hook_audit_call_ids(&activation.transcript_history);
    let hooks_already_ran = !prior_hook_calls.is_empty();
    if let Some(paths) = runtime.hook_paths_for_project(activation.scope.project())
        && !hooks_already_ran
    {
        let event_matcher = if activation.retry_interrupted {
            "resume"
        } else {
            "startup"
        };
        let (hook_messages, next_sequence) = runtime
            .run_session_start_hooks(
                paths,
                &activation.context,
                activation.attempt,
                event_matcher,
                activation.prior_transcript_sequence,
                activation.cancellation.clone(),
                operation_ref,
            )
            .await?;
        activation.prior_transcript_sequence = next_sequence;
        activation.transcript_history.extend(hook_messages);
    } else if hooks_already_ran && !has_hook_completion(&activation.transcript_history) {
        let notice = Message::new(
            MessageId::new(),
            Role::System,
            vec![ContentBlock::Text {
                text: "The SessionStart hook event was interrupted. Hull did not replay completed or remaining handlers because external outcomes may be uncertain.".to_owned(),
            }],
        );
        activation.prior_transcript_sequence =
            activation.prior_transcript_sequence.saturating_add(1);
        runtime
            .persist_transcript(
                activation.scope.project(),
                activation.run,
                activation.attempt,
                activation.prior_transcript_sequence,
                notice.clone(),
                activation.lease.fence,
                operation_ref,
            )
            .await?;
        activation.transcript_history.push(notice);
    }

    let mut prompt_veto = None;
    let mut pre_dispatch_error = None;
    if let Some(paths) = runtime.hook_paths_for_project(activation.scope.project()) {
        let prompt = latest_user_prompt(&activation.messages);
        if let Some(prompt) = prompt {
            match runtime
                .run_user_prompt_submit_hooks(
                    paths,
                    &activation.context,
                    activation.attempt,
                    activation.prior_transcript_sequence,
                    prompt,
                    activation.cancellation.clone(),
                    operation_ref,
                )
                .await
            {
                Ok((hook_messages, decision, next_sequence)) => {
                    activation.prior_transcript_sequence = next_sequence;
                    activation.transcript_history.extend(hook_messages);
                    if let Some(context_text) = decision.additional_context() {
                        let message = Message::new(
                            MessageId::new(),
                            Role::System,
                            vec![ContentBlock::Text {
                                text: format!(
                                    "Context from UserPromptSubmit hooks:\n{context_text}"
                                ),
                            }],
                        );
                        activation.prior_transcript_sequence =
                            activation.prior_transcript_sequence.saturating_add(1);
                        runtime
                            .persist_transcript(
                                activation.scope.project(),
                                activation.run,
                                activation.attempt,
                                activation.prior_transcript_sequence,
                                message.clone(),
                                activation.lease.fence,
                                operation_ref,
                            )
                            .await?;
                        activation.transcript_history.push(message);
                    }
                    if let hooks::BeforeDispatchDecision::Veto { reason } = decision {
                        prompt_veto = Some(reason);
                    }
                }
                Err(error) => pre_dispatch_error = Some(error),
            }
        }
    }

    Ok((prompt_veto, pre_dispatch_error))
}
