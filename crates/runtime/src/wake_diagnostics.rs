use crate::{RuntimeError, RuntimeStoreErrorKind};
use hull_core::{ProjectId, Timestamp, WakeId};

#[derive(Clone, Copy)]
pub enum Severity {
    Warning,
    Error,
}

/// Logs a bounded error category instead of formatting a Runtime or Store source chain.
pub fn report_runtime_error(
    severity: Severity,
    project: Option<ProjectId>,
    operation: &'static str,
    error: &RuntimeError,
) {
    report_runtime_error_details(severity, project, operation, None, error, None, None);
}

pub(crate) fn report_wake_retry(
    severity: Severity,
    project: ProjectId,
    wake: WakeId,
    operation: &'static str,
    error: &RuntimeError,
    retry_at: Option<Timestamp>,
) {
    report_runtime_error_details(
        severity,
        Some(project),
        operation,
        Some(wake),
        error,
        None,
        retry_at,
    );
}

pub(crate) fn report_wake_retry_persist_failed(
    project: ProjectId,
    wake: WakeId,
    error: &RuntimeError,
    secondary_error: &RuntimeError,
) {
    report_runtime_error_details(
        Severity::Error,
        Some(project),
        "wake_retry_persist_failed",
        Some(wake),
        error,
        Some(secondary_error),
        None,
    );
}

fn report_runtime_error_details(
    severity: Severity,
    project: Option<ProjectId>,
    operation: &'static str,
    wake: Option<WakeId>,
    error: &RuntimeError,
    secondary_error: Option<&RuntimeError>,
    retry_at: Option<Timestamp>,
) {
    let error_class = runtime_error_class(error);
    let secondary_error_class = secondary_error.map_or("none", runtime_error_class);
    match severity {
        Severity::Warning => tracing::warn!(
            ?project,
            ?wake,
            operation,
            error_class,
            secondary_error_class,
            ?retry_at,
            "Runtime operation failed"
        ),
        Severity::Error => tracing::error!(
            ?project,
            ?wake,
            operation,
            error_class,
            secondary_error_class,
            ?retry_at,
            "Runtime operation failed"
        ),
    }
}

fn runtime_error_class(error: &RuntimeError) -> &'static str {
    if matches!(error, RuntimeError::Provider(_)) {
        return "provider";
    }
    match error.store_error_kind() {
        Some(RuntimeStoreErrorKind::Database) => "store_database",
        Some(RuntimeStoreErrorKind::Filesystem) => "store_filesystem",
        Some(RuntimeStoreErrorKind::Serialization) => "store_serialization",
        Some(_) => "store",
        None => "runtime",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_store::StoreError;
    use std::{
        io,
        sync::{Arc, Mutex},
    };
    use tracing_subscriber::fmt::MakeWriter;

    #[derive(Clone, Default)]
    struct CapturedLog(Arc<Mutex<Vec<u8>>>);

    impl<'a> MakeWriter<'a> for CapturedLog {
        type Writer = Self;

        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    impl io::Write for CapturedLog {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0
                .lock()
                .map_err(|_| io::Error::other("log capture lock poisoned"))?
                .extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn runtime_error_log_redacts_store_source_text_but_keeps_safe_categories() {
        let writer = CapturedLog::default();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .without_time()
            .with_writer(writer.clone())
            .finish();
        let project = ProjectId::new();
        let error = RuntimeError::from_store(StoreError::Persistence(hull_store::PersistenceError::Io(
            io::Error::other("sensitive-path-sentinel"),
        )));
        let secondary_error = RuntimeError::from_store(StoreError::caused(
            StoreError::Persistence(hull_store::PersistenceError::Io(io::Error::other(
                "secondary-path-sentinel",
            ))),
            io::Error::other("secondary outer source"),
        ));

        tracing::subscriber::with_default(subscriber, || {
            report_wake_retry_persist_failed(project, WakeId::new(), &error, &secondary_error);
        });

        let output = String::from_utf8(writer.0.lock().unwrap().clone()).unwrap();
        assert!(output.contains("wake_retry_persist_failed"));
        assert!(output.contains("store_filesystem"));
        assert!(output.contains("secondary_error_class=\"store_filesystem\""));
        assert!(!output.contains("sensitive-path-sentinel"));
        assert!(!output.contains("secondary-path-sentinel"));
        assert!(!output.contains("secondary outer source"));
    }
}
