use hull_core::ProjectId;
use hull_runtime::RuntimeError;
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


}
