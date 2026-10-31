//! A redacted, lifecycle-backed snapshot of Runtime-owned MCP transports.

use std::{
    collections::{HashMap, HashSet},
    fmt,
    sync::Arc,
};

use futures_util::future::join_all;
use hull_mcp::SessionKey;
use serde::Serialize;

use crate::{Runtime, RuntimeError};

/// An opaque identifier for an MCP session key, stable only for one Runtime lifetime.
///
/// The value is generated from cryptographically secure random bytes. It contains no project,
/// endpoint, path, authorization, credential, or timestamp information.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct McpSessionId(uuid::Uuid);

impl fmt::Display for McpSessionId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

impl McpSessionId {
    fn random(used: &mut HashSet<Self>) -> Result<Self, RuntimeError> {
        for _ in 0..16 {
            let mut bytes = [0; 16];
            getrandom::fill(&mut bytes).map_err(|_| RuntimeError::McpSessionCountsUnavailable)?;
            bytes[6] = (bytes[6] & 0x0f) | 0x40;
            bytes[8] = (bytes[8] & 0x3f) | 0x80;
            let id = Self(uuid::Uuid::from_bytes(bytes));
            if used.insert(id) {
                return Ok(id);
            }
        }
        Err(RuntimeError::McpSessionCountsUnavailable)
    }
}

/// The number of RMCP-confirmed open local transports for one opaque session identity.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct McpSessionCount {
    /// Random identity scoped to the current Runtime lifetime.
    pub id: McpSessionId,
    /// RMCP-managed local transports whose cleanup has not completed.
    pub open_transports: usize,
}

impl Runtime {
    /// Returns a redacted snapshot of locally open MCP transports owned by this Runtime.
    ///
    /// Sessions are grouped internally by their opaque `SessionKey`, and identical shared session
    /// handles are counted once. A close request does not reduce the count until RMCP confirms
    /// local transport cleanup. This does not report remote server health. The check awaits each
    /// session's service mutex, so it can wait behind an in-flight MCP operation.
    ///
    /// # Errors
    /// Returns [`RuntimeError::McpSessionCountsUnavailable`] if the host session snapshot or
    /// opaque identifier registry cannot be read, or secure random bytes are unavailable. No
    /// partial snapshot is returned.
    pub async fn mcp_session_counts(&self) -> Result<Vec<McpSessionCount>, RuntimeError> {
        let mut sessions = self.inner.mcp_sessions.clone();
        {
            let contexts = self
                .inner
                .project_host_contexts
                .read()
                .map_err(|_| RuntimeError::McpSessionCountsUnavailable)?;
            sessions.extend(
                contexts
                    .values()
                    .flat_map(|context| context.mcp_sessions.iter().cloned()),
            );
        }

        let mut seen_handles = HashSet::with_capacity(sessions.len());
        sessions.retain(|session| seen_handles.insert(Arc::as_ptr(session) as usize));

        let states = join_all(sessions.iter().map(|session| session.is_transport_open())).await;
        let mut open_by_key = HashMap::<SessionKey, usize>::with_capacity(sessions.len());
        for (session, is_open) in sessions.iter().zip(states) {
            let count = open_by_key.entry(session.key().clone()).or_default();
            if is_open {
                *count = count.saturating_add(1);
            }
        }

        let mut ids = self
            .inner
            .mcp_session_ids
            .lock()
            .map_err(|_| RuntimeError::McpSessionCountsUnavailable)?;
        let mut used_ids = ids.values().copied().collect::<HashSet<_>>();
        let mut new_ids = Vec::new();
        for key in open_by_key.keys() {
            if !ids.contains_key(key) {
                new_ids.push((key.clone(), McpSessionId::random(&mut used_ids)?));
            }
        }
        ids.extend(new_ids);

        let mut counts = Vec::with_capacity(open_by_key.len());
        for (key, open_transports) in open_by_key {
            let Some(id) = ids.get(&key).copied() else {
                return Err(RuntimeError::McpSessionCountsUnavailable);
            };
            counts.push(McpSessionCount {
                id,
                open_transports,
            });
        }
        counts.sort_unstable_by_key(|count| count.id);
        Ok(counts)
    }
}
