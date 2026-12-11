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
    runtime.touch_host_mcp();
    // Launching a browser or parsing a screenshot can take most of a minute; Stop ends it sooner.
    let deadline = Timestamp::now()
        .as_utc()
        .checked_add(jiff::SignedDuration::from_secs(120))
        .ok()
        .and_then(Timestamp::from_utc)
        .ok_or(RuntimeError::McpCallRejected)?;
    // The server knows the tool by its own name, without Hull's `mcp__<server>__` prefix.
    let server_call = registration
        .schema()
        .name
        .strip_prefix(&crate::tools::mcp_tool_name(session.key().server(), ""))
        .and_then(|name| ToolCall::new(call.id(), name, call.arguments().clone()).ok())
        .ok_or(RuntimeError::UnknownTool)?;
    let request = McpCall::new(
        execution.run.clone(),
        server_call,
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

/// Maps transport failures to safe explanations without rendering arbitrary server text.
fn cause_summary(cause: Option<&str>) -> &'static str {
    let Some(cause) = cause else {
        return "the cause is unknown";
    };
    let cause = cause.to_ascii_lowercase();
    if cause.contains("connection refused") {
        "the server refused the connection"
    } else if cause.contains("timed out") || cause.contains("timeout") {
        "the server did not respond in time"
    } else if cause.contains("dns error")
        || cause.contains("failed to lookup address")
        || cause.contains("name or service not known")
    {
        "the server address could not be resolved"
    } else if cause.contains("unauthorized")
        || cause.contains("authentication failed")
        || cause.contains("authentication required")
    {
        "the server rejected authentication"
    } else if cause.contains("connection reset") || cause.contains("broken pipe") {
        "the connection closed unexpectedly"
    } else {
        "the cause is unknown"
    }
}

pub(super) async fn invoke_mcp_tool(
    request: &McpCall,
    session: &McpSession,
    cancellation: CancellationToken,
    dispatch_started: impl FnOnce() -> Option<super::super::tool_activity::ToolActivityGuard> + Send,
) -> Result<(ToolOutcome, Vec<(String, Vec<u8>)>), RuntimeError> {
    let mut error = match session
        .invoke_with_dispatch_hook(request, &cancellation, dispatch_started)
        .await
    {
        Ok((result, images)) => return Ok((result.outcome().clone(), images)),
        Err(error) => error,
    };
    // A transport failure arrives wrapped with its cause; the kind is the wrapped error.
    let cause = error.cause_text();
    while let McpError::Caused { context, .. } = error {
        error = *context;
    }
    let outcome = match error {
        McpError::CancelledBeforeDispatch | McpError::Closed => ToolOutcome::Cancelled,
        McpError::CallFailed(_) if cancellation.is_cancelled() => ToolOutcome::Cancelled,
        McpError::CallFailed(reason) => ToolOutcome::Error {
            code: "mcp_call_failed".into(),
            message: format!(
                "MCP call failed after it was sent ({reason}; cause: {}). It may still have acted; check state before retrying. It is not replayed.",
                cause_summary(cause.as_deref())
            ),
        },
        McpError::ScopeMismatch => return Err(RuntimeError::McpCallRejected),
        McpError::SignInNeeded => ToolOutcome::Error {
            code: "mcp_needs_sign_in".into(),
            message: "This MCP server needs sign-in, so the call was not sent. The user signs in from Settings > MCP.".into(),
        },
        _ => ToolOutcome::Error {
            code: "mcp_call_not_sent".into(),
            message: format!(
                "The MCP call was not sent: the server could not be reached or its tools changed (cause: {}). Nothing ran; check mcp_servers before retrying.",
                cause_summary(cause.as_deref())
            ),
        },
    };
    Ok((outcome, Vec::new()))
}

#[cfg(test)]
mod tests;
