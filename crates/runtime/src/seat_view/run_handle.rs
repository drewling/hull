use crate::{ProvisionalOutput, RunAdmitted, RuntimeError};
use tokio::sync::{mpsc, oneshot};

/// Admission, completion, and provisional deltas for one user-initiated seat message.
pub struct RunHandle {
    /// True when the seat was busy, so the message waits for its current turn and can still be
    /// taken back with [`Runtime::take_back_seat_message`](crate::Runtime::take_back_seat_message).
    pub queued: bool,
    /// Authoritative receipt sent after durable admission.
    pub admitted: oneshot::Receiver<Result<RunAdmitted, RuntimeError>>,
    /// Authoritative run completion. Closing the provisional stream does not complete the run.
    pub completion: oneshot::Receiver<Result<(), RuntimeError>>,
    /// Bounded provisional output for this run only.
    pub deltas: mpsc::Receiver<ProvisionalOutput>,
}

impl RunHandle {
    /// Waits until this request is admitted and its run finishes.
    ///
    /// # Errors
    /// Returns an error if admission, generation, or completion observation fails.
    pub async fn wait_for_completion(self) -> Result<(), RuntimeError> {
        let Self {
            admitted,
            completion,
            deltas,
            ..
        } = self;
        drop(deltas);
        admitted
            .await
            .map_err(|_| RuntimeError::StoreWorkerFailed)??;
        completion
            .await
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
    }
}
