//! Automatic compaction hooks share the active attempt's effect and transcript authority.

use super::{HookExecutionSpec, hooks};
use crate::{Runtime, RuntimeError};
use hull_core::{AttemptId, ContentBlock, ContentHash, Message, MessageId, Role, RunContext};
use std::collections::HashMap;
use tokio_util::sync::CancellationToken;

/// A transient summary failure can fall back to the unchanged request, which may then retry
/// compaction for the same prefix. Reuse settled hook context so user side effects run once.
#[derive(Default)]
pub(crate) struct AutomaticCompactionHooks {
    contexts: HashMap<ContentHash, Option<String>>,
}

impl AutomaticCompactionHooks {
    #[expect(
        clippy::too_many_lines,
        reason = "This lifecycle keeps its admission or hook execution and persistence steps ordered."
    )]
    pub(crate) async fn prepare(
        &mut self,
        runtime: &Runtime,
        context: &RunContext,
        attempt: AttemptId,
        source: &[Message],
        cancellation: CancellationToken,
    ) -> Result<Option<String>, RuntimeError> {
        let source_hash = ContentHash::sha256(
            &serde_json::to_vec(source).map_err(|_| RuntimeError::CommandPayloadEncoding)?,
        );
        if let Some(context) = self.contexts.get(&source_hash) {
            return Ok(context.clone());
        }
        let Some(paths) = runtime.hook_paths_for_run(context.project()) else {
            return Ok(None);
        };
        // Read once before any handler: edits made by a handler affect only a later event.
        let config = runtime
            .load_hook_config(&paths, cancellation.clone())
            .await?;
        let mut visible = runtime
            .persist_hook_config_diagnostics(context, attempt, config.diagnostics, false)
            .await?;
        let mut guidance = String::new();
        let mut invoked = false;
        for handler in config
            .handlers
            .into_iter()
            .filter(|handler| handler.matches(hooks::HookEvent::PreCompact, &["auto"]))
        {
            invoked = true;
            let (messages, _, prepared) = runtime
                .execute_hook_handler(
                    HookExecutionSpec {
                        paths: &paths,
                        handler: &handler,
                        context,
                        attempt,
                        event_input: serde_json::json!({
                            "trigger": "auto",
                            "custom_instructions": null,
                        }),
                    },
                    cancellation.clone(),
                    hooks::pre_compact_context,
                )
                .await?;
            visible.extend(messages);
            // The executor's row already reports a failed hook; only the size cap is new here.
            if let Ok(Some(text)) = prepared {
                if guidance.len().saturating_add(text.len()).saturating_add(1) > 32 * 1024 {
                    runtime
                        .persist_hook_text(
                            context,
                            attempt,
                            format!(
                                "Hook diagnostic from {}: combined PreCompact context exceeded the size limit",
                                handler.source
                            ),
                            &mut visible,
                        )
                        .await?;
                    continue;
                }
                if !guidance.is_empty() {
                    guidance.push('\n');
                }
                guidance.push_str(&text);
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
        // The marker is audit only, never shown in chat. It is not an authoritative prompt on later turns.
        let marker = Message::new(
            MessageId::new(),
            Role::HookNote,
            vec![ContentBlock::Text {
                text: format!(
                    "PreCompact: context prepared (trigger: auto; additional context: {})",
                    guidance.as_deref().unwrap_or("none")
                ),
            }],
        );
        runtime
            .persist_transcript(context.run, attempt, marker)
            .await?;
        self.contexts.insert(source_hash, guidance.clone());
        Ok(guidance)
    }
}
