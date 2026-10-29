//! Automatic compaction hooks share the active attempt's effect and transcript authority.

use super::{HookExecutionSpec, hooks};
use crate::{Runtime, RuntimeError};
use hull_core::{AttemptId, ContentBlock, ContentHash, Message, MessageId, Role, RunContext};
use hull_store::ProjectOperationRef;
use std::collections::HashMap;
use tokio_util::sync::CancellationToken;

/// A provider retry for an unchanged prefix reuses its settled hook context, not its effects.
#[derive(Default)]
pub(crate) struct AutomaticCompactionHooks {
    contexts: HashMap<ContentHash, Option<String>>,
}

impl AutomaticCompactionHooks {
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub(crate) async fn prepare(
        &mut self,
        runtime: &Runtime,
        context: &RunContext,
        attempt: AttemptId,
        source: &[Message],
        sequence: &mut u64,
        cancellation: CancellationToken,
        operation: ProjectOperationRef,
    ) -> Result<Option<String>, RuntimeError> {
        let source_hash = ContentHash::sha256(
            &serde_json::to_vec(source).map_err(|_| RuntimeError::CommandPayloadEncoding)?,
        );
        if let Some(context) = self.contexts.get(&source_hash) {
            return Ok(context.clone());
        }
        let Some(paths) = runtime.hook_paths_for_project(context.scope.project()) else {
            return Ok(None);
        };
        // Read once before any handler: edits made by a handler affect only a later event.
        let config = runtime
            .load_hook_config(&paths, cancellation.clone())
            .await?;
        let mut visible = Vec::new();
        for diagnostic in config.diagnostics {
            runtime
                .persist_hook_diagnostic(
                    context,
                    attempt,
                    sequence,
                    diagnostic.source.label(),
                    diagnostic.message,
                    &mut visible,
                    operation.clone(),
                )
                .await?;
        }
        let mut guidance = String::new();
        let mut invoked = false;
        for handler in config.handlers.into_iter().filter(|handler| {
            handler.event == hooks::HookEvent::PreCompact
                && handler
                    .matcher
                    .as_deref()
                    .is_none_or(|matcher| matcher == "auto")
        }) {
            invoked = true;
            let (_, outcome) = runtime
                .execute_hook_handler(
                    HookExecutionSpec {
                        paths: &paths,
                        handler: &handler,
                        context,
                        attempt,
                        event_input: serde_json::json!({
                            "trigger": "auto",
                            "custom_instructions": null,
                            "source_prefix_hash": source_hash.as_str(),
                        }),
                        operation: operation.clone(),
                    },
                    sequence,
                    cancellation.clone(),
                )
                .await?;
            match hooks::pre_compact_context(&outcome) {
                Ok(Some(text))
                    if guidance.len().saturating_add(text.len()).saturating_add(1) <= 32 * 1024 =>
                {
                    if !guidance.is_empty() {
                        guidance.push('\n');
                    }
                    guidance.push_str(&text);
                }
                Ok(None) => {}
                other => {
                    let reason = match other {
                        Err(reason) => reason,
                        _ => "combined PreCompact context exceeded the size limit",
                    };
                    runtime
                        .persist_hook_diagnostic(
                            context,
                            attempt,
                            sequence,
                            handler.source.label(),
                            reason,
                            &mut visible,
                            operation.clone(),
                        )
                        .await?;
                }
            }
        }
        if cancellation.is_cancelled() {
            return Err(RuntimeError::Provider(
                hull_providers::ProviderError::Cancelled,
            ));
        }
        let guidance = (!guidance.is_empty()).then_some(guidance);
        if !invoked {
            self.contexts.insert(source_hash, None);
            return Ok(None);
        }
        // The marker is display-only audit. It is not an authoritative prompt on later turns.
        let marker = Message::new(
            MessageId::new(),
            Role::System,
            vec![ContentBlock::Text {
                text: format!(
                    "hull_hook.PreCompactContext: {}",
                    serde_json::json!({
                        "trigger": "auto", "source_prefix_hash": source_hash.as_str(),
                        "additional_context": guidance,
                    })
                ),
            }],
        );
        *sequence = sequence.saturating_add(1);
        runtime
            .persist_transcript(
                context.scope.project(),
                context.run,
                attempt,
                *sequence,
                marker,
                context.owner,
                operation,
            )
            .await?;
        self.contexts.insert(source_hash, guidance.clone());
        Ok(guidance)
    }
}
