use super::{CancellationToken, McpCall, McpError, McpSession, RuntimeError, ToolOutcome};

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
        Err(McpError::Closed | McpError::StaleCatalog)
            if request.context.project().is_none()
                && request.project().is_some()
                && !cancellation.is_cancelled() =>
        {
            Ok(ToolOutcome::Denied {
                reason: "MCP tools changed or are unavailable. Send a new message to use the current catalog.".into(),
            })
        }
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
