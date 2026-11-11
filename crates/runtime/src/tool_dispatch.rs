use crate::{
    PreToolUseSpec, Runtime, RuntimeError, ToolInvocation, ToolRegistration, ToolScope,
    tool_outcome_class,
};
use hull_core::{ToolCall, ToolOutcome, ToolResult};
use hull_providers::ProviderError;

impl Runtime {
    #[tracing::instrument(name = "runtime.tool", skip_all, fields(
        run_id = %invocation.context.run.run,
        attempt_id = %invocation.context.attempt,
        tool_call_id = %invocation.call.id(),
        tool_round = invocation.tool_round,
    ))]
    pub(super) async fn dispatch_tool(
        &self,
        mut invocation: ToolInvocation,
    ) -> Result<(ToolCall, ToolResult), RuntimeError> {
        let context = invocation.context.run.clone();
        let registration = self.find_tool(&context, invocation.call.name()).await?;
        let scope = registration.tool.scope();
        let authorized = match scope {
            ToolScope::Host => true,
            ToolScope::Project(project) => context.project() == Some(project),
            ToolScope::ProjectLead(project) => {
                context.project() == Some(project)
                    && self
                        .active_project_lead_matches(project, context.run, context.owner)
                        .await?
            }
        };
        let denied = if !authorized {
            Some(ToolOutcome::Denied {
                reason: "tool is not authorized for this seat and project".into(),
            })
        } else if !valid_arguments(&registration, &invocation.call) {
            Some(invalid_arguments())
        } else {
            self.prepare_tool(&registration, &mut invocation).await?
        };
        let call = invocation.call.clone();
        let outcome = if let Some(outcome) = denied {
            outcome
        } else if invocation.cancellation.is_cancelled() {
            ToolOutcome::Cancelled
        } else {
            let _activity = if registration.is_mcp {
                None
            } else {
                self.inner
                    .tool_activity
                    .begin(context.run, invocation.context.attempt, call.id())
            };
            match registration.tool.execute(self, invocation).await {
                Ok(outcome) => outcome,
                Err(RuntimeError::InvalidToolArguments) => invalid_arguments(),
                Err(RuntimeError::ToolFailed) => crate::tools::tool_error(
                    "tool_failed",
                    "tool execution failed; check state before retrying",
                ),
                Err(error) => return Err(error),
            }
        };
        tracing::info!(
            outcome = tool_outcome_class(&outcome),
            "tool execution finished"
        );
        Ok((call.clone(), ToolResult::new(call.id(), outcome)))
    }

    async fn prepare_tool(
        &self,
        registration: &ToolRegistration,
        invocation: &mut ToolInvocation,
    ) -> Result<Option<ToolOutcome>, RuntimeError> {
        let context = &invocation.context.run;
        let Some(project) = context.project() else {
            return Ok(None);
        };
        if self
            .store_call(move |store| store.project_has_pending_mutation_snapshots(project))
            .await?
        {
            return Ok(Some(crate::tools::tool_error(
                "recovery_required",
                "A previous project patch could not be rolled back safely. No further tools will run until project recovery is resolved.",
            )));
        }
        let Some(paths) = self.hook_paths_for_project(project) else {
            return Ok(None);
        };
        let result = self
            .run_pre_tool_use_hooks(PreToolUseSpec {
                paths: &paths,
                context,
                attempt: invocation.context.attempt,
                schema: &registration.schema().schema,
                call: invocation.call.clone(),
                cancellation: invocation.cancellation.clone(),
            })
            .await;
        match result {
            Ok(Ok(call)) => {
                invocation.call = call;
                Ok(None)
            }
            Ok(Err(outcome)) => Ok(Some(outcome)),
            Err(RuntimeError::Provider(ProviderError::Cancelled)) => {
                Ok(Some(ToolOutcome::Cancelled))
            }
            Err(RuntimeError::InvalidToolArguments) => Ok(Some(invalid_arguments())),
            Err(error) => Err(error),
        }
    }
}

fn valid_arguments(registration: &ToolRegistration, call: &ToolCall) -> bool {
    call.provider_call_id().is_some()
        && (registration.is_mcp
            || crate::tool_schema::tool_arguments_match(
                &registration.schema().schema,
                call.arguments(),
            ))
}

fn invalid_arguments() -> ToolOutcome {
    crate::tools::tool_error(
        "invalid_tool_arguments",
        "tool arguments are invalid; correct them and try again",
    )
}
