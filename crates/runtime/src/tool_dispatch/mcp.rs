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
    // Launching a browser or parsing a screenshot can take most of a minute; Stop ends it sooner.
    let deadline = Timestamp::now()
        .as_utc()
        .checked_add(jiff::SignedDuration::from_secs(120))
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
    let (mut outcome, images) = invoke_mcp_tool(&request, session, cancellation, move || {
        activity.begin(run, attempt, call_id, None)
    })
    .await?;
    if let ToolOutcome::Success { content } = &mut outcome {
        for (media_type, bytes) in images {
            content.push(
                match runtime
                    .write_image_attachment(bytes, media_type.clone())
                    .await
                {
                    Ok(artifact) => hull_core::ContentBlock::Image { artifact },
                    Err(_) => hull_core::ContentBlock::Text {
                        text: format!(
                            "[{media_type} image left out: only PNG or JPEG up to 5 MiB]"
                        ),
                    },
                },
            );
        }
    }
    Ok(outcome)
}

pub(super) async fn invoke_mcp_tool(
    request: &McpCall,
    session: &McpSession,
    cancellation: CancellationToken,
    dispatch_started: impl FnOnce() -> Option<super::super::tool_activity::ToolActivityGuard> + Send,
) -> Result<(ToolOutcome, Vec<(String, Vec<u8>)>), RuntimeError> {
    let outcome = match session
        .invoke_with_dispatch_hook(request, &cancellation, dispatch_started)
        .await
    {
        Ok((result, images)) => return Ok((result.outcome().clone(), images)),
        Err(McpError::CancelledBeforeDispatch | McpError::Closed) => ToolOutcome::Cancelled,
        Err(McpError::CallFailed(_)) if cancellation.is_cancelled() => ToolOutcome::Cancelled,
        Err(McpError::CallFailed(reason)) => ToolOutcome::Error {
            code: "mcp_call_failed".into(),
            message: format!(
                "MCP call failed after it was sent ({reason}). It may still have acted; check state before retrying. It is not replayed."
            ),
        },
        Err(_) => return Err(RuntimeError::McpCallRejected),
    };
    Ok((outcome, Vec::new()))
}
