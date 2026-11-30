use super::{CancellationToken, McpError, McpSession, RuntimeError, ToolOutcome};
use hull_core::{McpCall, Timestamp, ToolCall};

pub(super) async fn invoke_registered_mcp(
    runtime: &crate::Runtime,
    execution: &crate::ToolExecutionContext,
    call: &ToolCall,
    registration: &crate::ToolRegistration,
    cancellation: CancellationToken,
) -> Result<ToolOutcome, RuntimeError> {
    let crate::ToolBackend::Mcp {
        session,
        catalog_revision,
        ..
    } = &registration.backend
    else {
        return Err(RuntimeError::UnknownTool);
    };
    let deadline = Timestamp::now()
        .as_utc()
        .checked_add(jiff::SignedDuration::from_secs(30))
        .ok()
        .and_then(Timestamp::from_utc)
        .ok_or(RuntimeError::McpCallRejected)?;
    let request = McpCall::new(
        execution.run.clone(),
        call.clone(),
        catalog_revision.clone(),
        registration.schema().schema_hash.clone(),
        deadline,
    );
    let activity = runtime.inner.tool_activity.clone();
    let run = execution.run.run;
    let attempt = execution.attempt;
    let call_id = call.id();
    invoke_mcp_tool(&request, session, cancellation, move || {
        activity.begin(run, attempt, call_id, None)
    })
    .await
}

pub(super) async fn invoke_mcp_tool(
    request: &McpCall,
    session: &McpSession,
    cancellation: CancellationToken,
    dispatch_started: impl FnOnce() -> Option<super::super::tool_activity::ToolActivityGuard> + Send,
) -> Result<ToolOutcome, RuntimeError> {
    match session
        .invoke_with_dispatch_hook(request, &cancellation, dispatch_started)
        .await
    {
        Ok(result) => Ok(result.outcome().clone()),
        Err(McpError::CancelledBeforeDispatch | McpError::Closed) => Ok(ToolOutcome::Cancelled),
        Err(McpError::CallFailed(_)) if cancellation.is_cancelled() => Ok(ToolOutcome::Cancelled),
        Err(McpError::CallFailed(_)) => Ok(ToolOutcome::Error {
            code: "mcp_call_failed".into(),
            message:
                "MCP call may have been sent; check state before retrying. It is not replayed."
                    .into(),
        }),
        Err(_) => Err(RuntimeError::McpCallRejected),
    }
}
