use super::{CancellationToken, McpError, McpSession, RuntimeError, ToolOutcome};
use hull_core::{McpCall, Timestamp, ToolCall};
use hull_mcp::FailureCause;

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
    // A Slack unread scan can take nearly three minutes; Stop ends it sooner.
    let deadline = Timestamp::now()
        .as_utc()
        .checked_add(jiff::SignedDuration::from_secs(300))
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
    #[cfg(target_os = "macos")]
    let active;
    #[cfg(target_os = "macos")]
    let worker = if let Some(server) = session.run_server() {
        active = runtime
            .inner
            .active
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .get(&run)
            .cloned()
            .ok_or(RuntimeError::McpCallRejected)?;
        tokio::select! {
            () = cancellation.cancelled() => return Ok(ToolOutcome::Cancelled),
            result = runtime.desktop_worker(&active,session,server) => match result {
                Ok(worker) => Some(worker),
                Err(error) => {
                    tracing::warn!(%error, "Desktop worker failed to start");
                    return Ok(crate::tools::tool_error("mcp_call_not_sent", "The desktop worker could not start. Nothing ran."));
                }
            },
        }
    } else {
        None
    };
    #[cfg(target_os = "macos")]
    let target = worker.as_deref().unwrap_or(session);
    #[cfg(not(target_os = "macos"))]
    let target = session.as_ref();
    let started = std::time::Instant::now();
    let (mut outcome, images) =
        invoke_mcp_tool(&request, session, target, cancellation, move || {
            activity.begin(run, attempt, call_id, None)
        })
        .await?;
    // The name and the time only: arguments and results can hold window titles and content.
    if session.run_server().is_some() && started.elapsed() > std::time::Duration::from_secs(2) {
        let tool = call.name();
        tracing::warn!(
            tool,
            seconds = started.elapsed().as_secs_f32(),
            "Slow desktop call"
        );
    }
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
                            "[{media_type} image left out: only PNG, JPEG or WebP up to 32 MiB]"
                        ),
                    },
                },
            );
        }
    }
    Ok(outcome)
}

/// Safe wording for a failure kind; the server's own text is never shown.
fn cause_summary(cause: Option<FailureCause>) -> String {
    match cause {
        None => "the cause is unknown".into(),
        Some(FailureCause::ServerError(code)) => {
            format!("the server answered with error code {code}")
        }
        Some(FailureCause::AuthRejected) => "the server rejected authentication".into(),
        Some(FailureCause::SessionExpired) => "the server ended its session".into(),
        Some(FailureCause::HttpStatus(status)) => format!("the server answered HTTP {status}"),
        Some(FailureCause::TimedOut) => "the server did not respond in time".into(),
        Some(FailureCause::Unreachable) => "the server could not be reached".into(),
        Some(FailureCause::ConnectionLost) => "the connection closed unexpectedly".into(),
    }
}

pub(super) async fn invoke_mcp_tool(
    request: &McpCall,
    session: &McpSession,
    target: &McpSession,
    cancellation: CancellationToken,
    dispatch_started: impl FnOnce() -> Option<super::super::tool_activity::ToolActivityGuard> + Send,
) -> Result<(ToolOutcome, Vec<(String, Vec<u8>)>), RuntimeError> {
    let mut error = match session
        .invoke_on(target, request, &cancellation, dispatch_started)
        .await
    {
        Ok((result, images)) => return Ok((result.outcome().clone(), images)),
        Err(error) => error,
    };
    // A transport failure arrives wrapped with its cause; the kind is the wrapped error.
    let cause = error.cause();
    while let McpError::Caused { context, .. } = error {
        error = *context;
    }
    let outcome = match error {
        McpError::CancelledBeforeDispatch | McpError::Closed => ToolOutcome::Cancelled,
        McpError::CallFailed(_) if cancellation.is_cancelled() => ToolOutcome::Cancelled,
        // These two are rejected before the server runs anything, so the call is safe to repeat.
        McpError::CallFailed(_) if cause == Some(FailureCause::AuthRejected) => ToolOutcome::Error {
            code: "mcp_needs_sign_in".into(),
            message: "The MCP server rejected authentication, so the call did not run. The user signs in again from Settings > MCP servers.".into(),
        },
        McpError::CallFailed(_) if cause == Some(FailureCause::SessionExpired) => ToolOutcome::Error {
            code: "mcp_session_expired".into(),
            message: "The MCP server ended its session and rejected the call before running it. Hull reconnects on the next turn; the call was not replayed.".into(),
        },
        McpError::CallFailed(reason) => ToolOutcome::Error {
            code: if cause == Some(FailureCause::TimedOut) {
                super::TOOL_TIMED_OUT.into()
            } else {
                "mcp_call_failed".into()
            },
            message: format!(
                "MCP call failed after it was sent ({reason}; cause: {}). It may still have acted; check state before retrying. It is not replayed.",
                cause_summary(cause)
            ),
        },
        McpError::ScopeMismatch => return Err(RuntimeError::McpCallRejected),
        McpError::SignInNeeded => ToolOutcome::Error {
            code: "mcp_needs_sign_in".into(),
            message: "This MCP server needs sign-in, so the call was not sent. The user signs in from Settings > MCP servers.".into(),
        },
        _ => ToolOutcome::Error {
            code: "mcp_call_not_sent".into(),
            message: format!(
                "The MCP call was not sent: the server could not be reached or its tools changed (cause: {}). Nothing ran; check mcp_servers before retrying.",
                cause_summary(cause)
            ),
        },
    };
    Ok((outcome, Vec::new()))
}

#[cfg(test)]
mod tests;
