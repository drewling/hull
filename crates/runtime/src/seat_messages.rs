use crate::{DeliverSeatMessageInput, ProjectId, RunAdmitted, RuntimeError, RuntimeInner, SeatId};
use std::{collections::VecDeque, sync::Arc};
use tokio::sync::{Notify, mpsc, oneshot};
use tokio_util::sync::DropGuard;

pub(super) struct QueuedSeatMessage {
    pub(super) input: DeliverSeatMessageInput,
    pub(super) pending_message: Option<hull_store::PendingMessage>,
    pub(super) started: oneshot::Sender<Result<RunAdmitted, RuntimeError>>,
    pub(super) completion: oneshot::Sender<Result<(), RuntimeError>>,
    pub(super) cancellation_finished: Option<DropGuard>,
    pub(super) provisional_events: mpsc::Sender<crate::ProvisionalOutput>,
    /// Being answered beside the running turn, which does not read it until then.
    pub(super) replying: bool,
    /// A teammate's interrupt, which even the user's next message waits behind.
    pub(super) urgent: bool,
}

pub(super) struct QueuedSeatMessages {
    pub(super) messages: VecDeque<QueuedSeatMessage>,
    pub(super) worker_running: bool,
    pub(super) changed: Arc<Notify>,
}

pub(super) type SeatKey = (Option<ProjectId>, SeatId);

impl RuntimeInner {
    pub(super) fn notify_queued_seat_messages(&self, key: SeatKey) {
        if let Ok(queues) = self.queued_seat_messages.lock()
            && let Some(queue) = queues.get(&key)
        {
            queue.changed.notify_one();
        }
    }
}
