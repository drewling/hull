use std::{collections::HashSet, error::Error};

use hull_runtime::{McpSessionId, Runtime};

pub(super) type SessionId = McpSessionId;

pub(super) async fn verify_stage(
    runtime: &Runtime,
    stage: &str,
    expected_ids: Option<&[SessionId]>,
    expected_keys: usize,
) -> Result<Vec<SessionId>, Box<dyn Error>> {
    let counts = runtime.mcp_session_counts().await?;
    if counts.len() != expected_keys {
        return Err(format!(
            "MCP session key count changed at {stage}: expected {expected_keys}, observed {}",
            counts.len()
        )
        .into());
    }
    if counts.iter().any(|count| count.open_transports != 1) {
        return Err(format!(
            "MCP session transport count changed at {stage}: every fixture key should have one open transport"
        )
        .into());
    }

    let ids = counts.iter().map(|count| count.id).collect::<Vec<_>>();
    let unique_ids = ids.iter().copied().collect::<HashSet<_>>();
    if unique_ids.len() != ids.len() {
        return Err(format!("MCP session keys were not distinct at {stage}").into());
    }
    if expected_ids.is_some_and(|expected| expected != ids.as_slice()) {
        return Err(format!("MCP session key identity changed at {stage}").into());
    }

    for count in counts {
        println!(
            "mcp_session_count,stage={stage},session_id={},open_transports={}",
            count.id, count.open_transports
        );
    }
    Ok(ids)
}
