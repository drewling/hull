use std::collections::{HashMap, HashSet};

use hull_core::{ContentHash, ToolCall, ToolOutcome};

const WARN_AT: u8 = 3;
const BLOCK_AT: u8 = 5;
const REPEATED_CALL_BLOCK_AT: u8 = 2;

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
    consecutive_calls: HashMap<CallIdentity, u8>,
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

    /// Counts consecutive dispatched calls, independently of their outcomes.
    pub(super) fn observe_dispatched_call(&mut self, call: &ToolCall) -> bool {
        let Some(identity) = Self::call_identity(call) else {
            return false;
        };
        if !self.consecutive_calls.contains_key(&identity) {
            self.consecutive_calls.clear();
            self.consecutive_calls.insert(identity, 1);
            return false;
        }

        let count = self.consecutive_calls.entry(identity.clone()).or_default();
        *count = count.saturating_add(1);
        if *count >= REPEATED_CALL_BLOCK_AT {
            self.blocked_calls.insert(identity);
            true
        } else {
            false
        }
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
    use super::{FailureAction, ToolFailureLoop};
    use hull_core::{ToolCall, ToolCallId, ToolOutcome};

    fn failed_call(arguments: serde_json::Value, code: &str) -> (ToolCall, ToolOutcome) {
        (
            ToolCall::new(ToolCallId::new(), "project.edit", arguments).unwrap(),
            ToolOutcome::Error {
                code: code.to_owned(),
                message: "request failed".to_owned(),
            },
        )
    }

    #[test]
    fn repeated_failure_warns_at_three_and_blocks_only_after_five() {
        let mut guard = ToolFailureLoop::default();
        let (call, error) = failed_call(serde_json::json!({"path":"src/lib.rs"}), "write_failed");

        assert_eq!(guard.observe(&call, &error), FailureAction::None);
        assert_eq!(guard.observe(&call, &error), FailureAction::None);
        assert_eq!(guard.observe(&call, &error), FailureAction::Warn);
        assert!(!guard.is_blocked(&call));
        assert_eq!(guard.observe(&call, &error), FailureAction::None);
        assert_eq!(guard.observe(&call, &error), FailureAction::Block);
        assert!(guard.is_blocked(&call));
    }

    #[test]
    fn changed_arguments_or_error_have_independent_failure_counts() {
        let mut guard = ToolFailureLoop::default();
        let (call, error) = failed_call(serde_json::json!({"path":"src/lib.rs"}), "write_failed");
        for _ in 0..2 {
            assert_eq!(guard.observe(&call, &error), FailureAction::None);
        }
        let (changed_args, _) =
            failed_call(serde_json::json!({"path":"src/main.rs"}), "write_failed");
        assert_eq!(guard.observe(&changed_args, &error), FailureAction::None);
        let (_, changed_error) =
            failed_call(serde_json::json!({"path":"src/lib.rs"}), "stale_file");
        assert_eq!(guard.observe(&call, &changed_error), FailureAction::None);
        assert_eq!(guard.observe(&call, &error), FailureAction::Warn);
        assert!(!guard.is_blocked(&changed_args));
    }

    #[test]
    fn non_error_outcomes_do_not_clear_or_increment_failure_counts() {
        let mut guard = ToolFailureLoop::default();
        let (call, error) = failed_call(serde_json::json!({"path":"src/lib.rs"}), "write_failed");
        assert_eq!(guard.observe(&call, &error), FailureAction::None);
        assert_eq!(
            guard.observe(
                &call,
                &ToolOutcome::Success {
                    content: Vec::new()
                }
            ),
            FailureAction::None
        );
        assert_eq!(guard.observe(&call, &error), FailureAction::None);
        assert_eq!(guard.observe(&call, &error), FailureAction::Warn);
    }

    #[test]
    fn consecutive_identical_dispatches_block_after_two_calls() {
        let mut guard = ToolFailureLoop::default();
        let (call, _) = failed_call(serde_json::json!({"path":"src/lib.rs"}), "write_failed");

        assert!(!guard.observe_dispatched_call(&call));
        assert!(!guard.is_blocked(&call));
        assert!(guard.observe_dispatched_call(&call));
        assert!(guard.is_blocked(&call));
    }

    #[test]
    fn different_dispatched_arguments_reset_the_consecutive_call_count() {
        let mut guard = ToolFailureLoop::default();
        let (call, _) = failed_call(serde_json::json!({"path":"src/lib.rs"}), "write_failed");
        let (changed_args, _) =
            failed_call(serde_json::json!({"path":"src/main.rs"}), "write_failed");

        assert!(!guard.observe_dispatched_call(&call));
        assert!(!guard.observe_dispatched_call(&changed_args));
        assert!(!guard.observe_dispatched_call(&call));
        assert!(!guard.is_blocked(&call));
        assert!(guard.observe_dispatched_call(&call));
        assert!(guard.is_blocked(&call));
        assert!(!guard.is_blocked(&changed_args));
    }

    #[test]
    fn blocked_call_stops_only_after_its_result_was_returned_in_a_prior_round() {
        let mut guard = ToolFailureLoop::default();
        let (call, error) = failed_call(serde_json::json!({"path":"src/lib.rs"}), "write_failed");
        for _ in 0..5 {
            guard.observe(&call, &error);
        }
        assert!(guard.is_blocked(&call));
        assert!(!guard.was_blocked_after_provider_feedback(&call));

        guard.record_blocked_feedback(&call);
        assert!(!guard.was_blocked_after_provider_feedback(&call));
        guard.finish_tool_round();
        assert!(guard.was_blocked_after_provider_feedback(&call));

        let (changed_args, _) =
            failed_call(serde_json::json!({"path":"src/main.rs"}), "write_failed");
        assert!(!guard.is_blocked(&changed_args));
        assert!(!guard.was_blocked_after_provider_feedback(&changed_args));
    }
}
