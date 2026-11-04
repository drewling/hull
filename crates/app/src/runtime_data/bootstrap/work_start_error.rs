use hull_core::ProjectId;
use hull_runtime::{RuntimeError, StoreError};
use std::{error::Error, fmt, future::Future};
use tokio::{runtime::Handle, sync::oneshot, task::JoinError};

pub(super) struct WorkStartError {
    operation: &'static str,
    message: String,
    cause: Option<Cause>,
}

enum Cause {
    Runtime(RuntimeError),
    Executor(JoinError),
    CompletionChannel(oneshot::error::RecvError),
}

impl WorkStartError {
    pub(super) fn safe(operation: &'static str, message: impl Into<String>) -> Self {
        Self {
            operation,
            message: message.into(),
            cause: None,
        }
    }

    pub(super) fn runtime(
        operation: &'static str,
        message: impl Into<String>,
        cause: RuntimeError,
    ) -> Self {
        Self {
            operation,
            message: message.into(),
            cause: Some(Cause::Runtime(cause)),
        }
    }

    pub(super) fn executor(
        operation: &'static str,
        message: impl Into<String>,
        cause: JoinError,
    ) -> Self {
        Self {
            operation,
            message: message.into(),
            cause: Some(Cause::Executor(cause)),
        }
    }

    pub(super) fn completion_channel(
        operation: &'static str,
        message: impl Into<String>,
        cause: oneshot::error::RecvError,
    ) -> Self {
        Self {
            operation,
            message: message.into(),
            cause: Some(Cause::CompletionChannel(cause)),
        }
    }

    pub(super) async fn execute<T, F>(
        executor: &Handle,
        operation: &'static str,
        runtime_message: &'static str,
        executor_message: &'static str,
        future: F,
    ) -> Result<T, Self>
    where
        T: Send + 'static,
        F: Future<Output = Result<T, RuntimeError>> + Send + 'static,
    {
        executor
            .spawn(future)
            .await
            .map_err(|error| Self::executor(operation, executor_message, error))?
            .map_err(|error| {
                let message = if error.is_project_archived() {
                    "This project is archived. Unarchive it before starting work."
                } else {
                    runtime_message
                };
                Self::runtime(operation, message, error)
            })
    }

    pub(super) fn report(&self, project: ProjectId) {
        tracing::warn!(
            %project,
            operation = self.operation,
            cause_class = self.cause_class(),
            runtime_error_variant = self.runtime_error_variant(),
            store_error_class = self.store_error_class(),
            "New Work operation failed"
        );
    }
}

impl fmt::Debug for WorkStartError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WorkStartError")
            .field("operation", &self.operation)
            .field("message", &self.message)
            .field("cause", &self.cause_class())
            .finish()
    }
}

impl WorkStartError {
    fn cause_class(&self) -> &'static str {
        match &self.cause {
            Some(Cause::Runtime(RuntimeError::Store(_))) => "store",
            Some(Cause::Runtime(RuntimeError::Provider(_))) => "provider",
            Some(Cause::Runtime(_)) => "runtime",
            Some(Cause::Executor(error)) if error.is_panic() => "executor_panicked",
            Some(Cause::Executor(_)) => "executor_cancelled",
            Some(Cause::CompletionChannel(_)) => "completion_channel_closed",
            None => "none",
        }
    }

    pub(super) fn runtime_error_variant(&self) -> &'static str {
        fn name(error: &RuntimeError) -> &'static str {
            match error {
                RuntimeError::Store(_) => "Store",
                RuntimeError::Provider(_) => "Provider",
                RuntimeError::BlockedRunRequiresSafeResume => "BlockedRunRequiresSafeResume",
                RuntimeError::DispatchCertaintyPersistFailed(_) => "DispatchCertaintyPersistFailed",
                RuntimeError::SavedPlanRefreshFailed(_) => "SavedPlanRefreshFailed",
                RuntimeError::ProviderRoutePreflight(_) => "ProviderRoutePreflight",
                RuntimeError::ShuttingDown => "ShuttingDown",
                RuntimeError::RunNotActive => "RunNotActive",
                RuntimeError::ToolActivityAlreadyObserved => "ToolActivityAlreadyObserved",
                RuntimeError::UnknownRoute => "UnknownRoute",
                RuntimeError::UnsupportedCapability => "UnsupportedCapability",
                RuntimeError::ProviderRouteSettingsChanged => "ProviderRouteSettingsChanged",
                RuntimeError::SeatModelRouteUnavailable => "SeatModelRouteUnavailable",
                RuntimeError::InvalidRouteSet => "InvalidRouteSet",
                RuntimeError::ToolsNotSupported => "ToolsNotSupported",
                RuntimeError::TextOnlyToolCall => "TextOnlyToolCall",
                RuntimeError::IncompleteStream => "IncompleteStream",
                RuntimeError::PreviousRunFailed => "PreviousRunFailed",
                RuntimeError::PreviousRunUncertain => "PreviousRunUncertain",
                RuntimeError::StartupReconciliationRequired => "StartupReconciliationRequired",
                RuntimeError::InvalidToolRegistration => "InvalidToolRegistration",
                RuntimeError::McpSetup => "McpSetup",
                RuntimeError::McpSessionCountsUnavailable => "McpSessionCountsUnavailable",
                RuntimeError::ProviderUsageUnavailable => "ProviderUsageUnavailable",
                RuntimeError::McpShutdown => "McpShutdown",
                RuntimeError::McpCallRejected => "McpCallRejected",
                RuntimeError::UnknownTool => "UnknownTool",
                RuntimeError::InvalidToolArguments => "InvalidToolArguments",
                RuntimeError::HookFailed(_) => "HookFailed",
                RuntimeError::ToolRoundLimit => "ToolRoundLimit",
                RuntimeError::ContextWindowExceeded => "ContextWindowExceeded",
                RuntimeError::ContextCompactionUnavailable => "ContextCompactionUnavailable",
                RuntimeError::ContextCheckpointUnavailable => "ContextCheckpointUnavailable",
                RuntimeError::ContextCheckpointUnavailableCause(_) => {
                    "ContextCheckpointUnavailableCause"
                }
                RuntimeError::ContextCheckpointRecoveryRequired => {
                    "ContextCheckpointRecoveryRequired"
                }
                RuntimeError::ContextSourceUnavailable => "ContextSourceUnavailable",
                RuntimeError::ContextSourceUnavailableCause(_) => "ContextSourceUnavailableCause",
                RuntimeError::PromptContextSeatUnavailable => "PromptContextSeatUnavailable",
                RuntimeError::PromptInstructionSourceLimit(_) => "PromptInstructionSourceLimit",
                RuntimeError::InvalidSeatTurnLimit => "InvalidSeatTurnLimit",
                RuntimeError::EffectOutcomeUncertain => "EffectOutcomeUncertain",
                RuntimeError::ArtifactWrite => "ArtifactWrite",
                RuntimeError::ArtifactWriteCause(_) => "ArtifactWriteCause",
                RuntimeError::TranscriptRead => "TranscriptRead",
                RuntimeError::TranscriptReadCause(_) => "TranscriptReadCause",
                RuntimeError::StoreWorkerFailed => "StoreWorkerFailed",
                RuntimeError::StoreWorkerFailedCause(_) => "StoreWorkerFailedCause",
                RuntimeError::CommandDiscoveryWorkerFailedCause(_) => {
                    "CommandDiscoveryWorkerFailedCause"
                }
                RuntimeError::CommandPayloadEncoding => "CommandPayloadEncoding",
                RuntimeError::CommandPayloadEncodingCause(_) => "CommandPayloadEncodingCause",
                RuntimeError::InvalidDecisionReadContext => "InvalidDecisionReadContext",
                RuntimeError::InvalidProjectRoot => "InvalidProjectRoot",
                RuntimeError::InvalidProjectCommand => "InvalidProjectCommand",
                RuntimeError::ProjectUndoFailed(_) => "ProjectUndoFailed",
                RuntimeError::InvalidWorkExecutionInput => "InvalidWorkExecutionInput",
                RuntimeError::InvalidUserModelInput => "InvalidUserModelInput",
                RuntimeError::UserModelRewriteUnavailable => "UserModelRewriteUnavailable",
                RuntimeError::UserModelRewriteLimitExceeded => "UserModelRewriteLimitExceeded",
                RuntimeError::InvalidUserModelRewriteOutput => "InvalidUserModelRewriteOutput",
                RuntimeError::UserModelRewriteStale => "UserModelRewriteStale",
                RuntimeError::InvalidSeatMessage => "InvalidSeatMessage",
                _ => "Other",
            }
        }

        match &self.cause {
            Some(Cause::Runtime(error)) => name(error),
            Some(Cause::Executor(_)) => "Executor",
            Some(Cause::CompletionChannel(_)) => "CompletionChannel",
            None => "None",
        }
    }

    fn store_error_class(&self) -> &'static str {
        fn classify(error: &StoreError) -> &'static str {
            match error {
                StoreError::Caused { context, .. } => classify(context),
                StoreError::LifecycleBlocked => "lifecycle_blocked",
                StoreError::RevisionConflict => "revision_conflict",
                StoreError::ProjectArchived => "project_archived",
                StoreError::ProjectNotFound => "project_not_found",
                StoreError::SeatNotFound => "seat_not_found",
                StoreError::Io(_) => "io",
                StoreError::Sqlite(_) => "sqlite",
                StoreError::Serialization(_) => "serialization",
                _ => "other_store",
            }
        }

        match &self.cause {
            Some(Cause::Runtime(RuntimeError::Store(error))) => classify(error),
            _ => "not_store",
        }
    }
}

impl fmt::Display for WorkStartError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl Error for WorkStartError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match &self.cause {
            Some(Cause::Runtime(error)) => Some(error),
            Some(Cause::Executor(error)) => Some(error),
            Some(Cause::CompletionChannel(error)) => Some(error),
            None => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_variant_diagnostic_is_static_and_does_not_expose_error_content() {
        let error = WorkStartError::runtime(
            "start_run",
            "The work could not be started.",
            RuntimeError::HookFailed("sensitive hook output".to_owned()),
        );

        assert_eq!(error.runtime_error_variant(), "HookFailed");
        assert!(!format!("{error:?}").contains("sensitive hook output"));
    }

    #[test]
    fn runtime_cause_is_retained_without_exposing_it_in_display_or_debug() {
        let secret = "sensitive filesystem path";
        let source =
            RuntimeError::Store(hull_runtime::StoreError::Io(std::io::Error::other(secret)));
        let error = WorkStartError::runtime("save_work", "The work could not be saved.", source);

        assert_eq!(error.to_string(), "The work could not be saved.");
        assert!(!format!("{error:?}").contains(secret));
        let runtime_cause = Error::source(&error)
            .and_then(|source| source.downcast_ref::<RuntimeError>())
            .expect("the Runtime error remains available as the typed source");
        assert!(matches!(runtime_cause, RuntimeError::Store(_)));
        assert!(
            runtime_cause
                .source()
                .is_some_and(|source| source.to_string().contains(secret))
        );
    }

    #[test]
    fn store_error_class_reports_a_static_lifecycle_category() {
        let error = WorkStartError::runtime(
            "prepare_seat",
            "A seat could not be prepared for this work. Retry the same request.",
            RuntimeError::Store(StoreError::LifecycleBlocked),
        );

        assert_eq!(error.cause_class(), "store");
        assert_eq!(error.store_error_class(), "lifecycle_blocked");
    }

    #[test]
    fn nested_store_error_class_is_static_and_unknown_details_stay_redacted() {
        let secret = "sensitive filesystem path";
        let error = WorkStartError::runtime(
            "prepare_seat",
            "A seat could not be prepared for this work. Retry the same request.",
            RuntimeError::Store(StoreError::Caused {
                context: Box::new(StoreError::Io(std::io::Error::other(secret))),
                source: Box::new(std::io::Error::other("sensitive wrapper detail")),
            }),
        );

        assert_eq!(error.store_error_class(), "io");
        assert!(!error.store_error_class().contains(secret));
        assert!(!format!("{error:?}").contains(secret));
        assert!(!format!("{error:?}").contains("sensitive wrapper detail"));
    }

    #[test]
    fn unclassified_store_error_uses_a_safe_fallback() {
        let error = WorkStartError::runtime(
            "prepare_seat",
            "A seat could not be prepared for this work. Retry the same request.",
            RuntimeError::Store(StoreError::Poisoned),
        );

        assert_eq!(error.store_error_class(), "other_store");
    }

    #[tokio::test]
    async fn executor_panic_payload_is_retained_but_redacted_from_debug() {
        let task = tokio::spawn(async { panic!("sensitive panic payload") });
        let source = task.await.expect_err("task should panic");
        let error = WorkStartError::executor(
            "check_seats",
            "Project seats could not be checked. Try again.",
            source,
        );

        assert!(!format!("{error:?}").contains("sensitive panic payload"));
        assert!(
            Error::source(&error)
                .and_then(|source| source.downcast_ref::<JoinError>())
                .is_some_and(JoinError::is_panic)
        );
    }

    #[tokio::test]
    async fn closed_completion_channel_is_retained_as_a_typed_source() {
        let (sender, receiver) = oneshot::channel::<()>();
        drop(sender);
        let cause = receiver
            .await
            .expect_err("dropping the sender closes the completion channel");
        let error = WorkStartError::completion_channel(
            "confirm_run",
            "The Runtime stopped before the run could be confirmed.",
            cause,
        );

        assert_eq!(
            error.to_string(),
            "The Runtime stopped before the run could be confirmed."
        );
        assert!(
            Error::source(&error)
                .and_then(|source| source.downcast_ref::<oneshot::error::RecvError>())
                .is_some()
        );
        assert_eq!(error.cause_class(), "completion_channel_closed");
    }
}
