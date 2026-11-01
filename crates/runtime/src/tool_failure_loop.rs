use std::collections::{HashMap, HashSet};

use hull_core::{ContentHash, ToolCall, ToolOutcome};

const WARN_AT: u8 = 3;
const BLOCK_AT: u8 = 5;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct CallIdentity {
    tool_name: String,
    arguments_hash: ContentHash,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct FailureIdentity {
    call: CallIdentity,
    error_code: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum FailureAction {
    None,
    Warn,
    Block,
}

#[derive(Default)]
pub(super) struct ToolFailureLoop {
    failures: HashMap<FailureIdentity, u8>,
    blocked_calls: HashSet<CallIdentity>,
    blocked_calls_shown_to_provider: HashSet<CallIdentity>,
    blocked_calls_pending_feedback: HashSet<CallIdentity>,
}

impl ToolFailureLoop {
    pub(super) fn is_blocked(&self, call: &ToolCall) -> bool {
        Self::call_identity(call).is_some_and(|identity| self.blocked_calls.contains(&identity))
    }

    pub(super) fn was_blocked_after_provider_feedback(&self, call: &ToolCall) -> bool {
        Self::call_identity(call)
            .is_some_and(|identity| self.blocked_calls_shown_to_provider.contains(&identity))
    }

    pub(super) fn record_blocked_feedback(&mut self, call: &ToolCall) {
        if let Some(identity) = Self::call_identity(call) {
            self.blocked_calls_pending_feedback.insert(identity);
        }
    }

    pub(super) fn finish_tool_round(&mut self) {
        self.blocked_calls_shown_to_provider
            .extend(self.blocked_calls_pending_feedback.drain());
    }

    /// Records definitive error outcomes for the current user message.
    pub(super) fn observe(&mut self, call: &ToolCall, outcome: &ToolOutcome) -> FailureAction {
        let ToolOutcome::Error { code, .. } = outcome else {
            return FailureAction::None;
        };
        let Some(call_identity) = Self::call_identity(call) else {
            return FailureAction::None;
        };
        let identity = FailureIdentity {
            call: call_identity.clone(),
            error_code: code.clone(),
        };
        let failures = self.failures.entry(identity).or_default();
        *failures = failures.saturating_add(1);
        match *failures {
            WARN_AT => FailureAction::Warn,
            BLOCK_AT => {
                self.blocked_calls.insert(call_identity);
                FailureAction::Block
            }
            _ => FailureAction::None,
        }
    }

    fn call_identity(call: &ToolCall) -> Option<CallIdentity> {
        let arguments = serde_json::to_vec(call.arguments()).ok()?;
        Some(CallIdentity {
            tool_name: call.name().to_owned(),
            arguments_hash: ContentHash::sha256(&arguments),
        })
    }
}

#[cfg(test)]
mod tests {
    
    












}
