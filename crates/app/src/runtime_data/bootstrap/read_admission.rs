use super::{Arc, CancellationToken, HashMap, MAX_ACTIVE_READS, Mutex, Notify};

pub(super) struct Reads {
    pub(super) accepting: bool,
    pub(super) active: usize,
    pub(super) foreground: usize,
    pub(super) cancellable: HashMap<u64, CancellationToken>,
    pub(super) next_cancellable_id: u64,
}

pub(super) enum ReadAdmission {
    Acquired(ReadGuard),
    Busy,
    Closed,
}

pub(in crate::runtime_data) struct ReadTracker {
    pub(super) reads: Mutex<Reads>,
    changed: Notify,
}

impl ReadTracker {
    pub(super) fn new() -> Self {
        Self {
            reads: Mutex::new(Reads {
                accepting: true,
                active: 0,
                foreground: 0,
                cancellable: HashMap::new(),
                next_cancellable_id: 0,
            }),
            changed: Notify::new(),
        }
    }

    pub(super) fn begin(self: &Arc<Self>) -> ReadAdmission {
        let mut reads = self
            .reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !reads.accepting {
            return ReadAdmission::Closed;
        }
        if reads.foreground >= MAX_ACTIVE_READS {
            return ReadAdmission::Busy;
        }
        reads.active += 1;
        reads.foreground += 1;
        ReadAdmission::Acquired(ReadGuard {
            tracker: self.clone(),
            foreground: true,
            cancellable_id: None,
        })
    }

    pub(super) async fn begin_when_available(self: &Arc<Self>) -> Option<ReadGuard> {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();

            let acquired = {
                let mut reads = self
                    .reads
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if !reads.accepting {
                    return None;
                }
                if reads.foreground < MAX_ACTIVE_READS {
                    reads.active += 1;
                    reads.foreground += 1;
                    true
                } else {
                    false
                }
            };
            if acquired {
                return Some(ReadGuard {
                    tracker: self.clone(),
                    foreground: true,
                    cancellable_id: None,
                });
            }
            changed.await;
        }
    }

    pub(super) fn is_accepting(&self) -> bool {
        self.reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .accepting
    }

    pub(in crate::runtime_data) fn begin_operation(self: &Arc<Self>) -> Option<ReadGuard> {
        let mut reads = self
            .reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !reads.accepting {
            return None;
        }
        reads.active += 1;
        Some(ReadGuard {
            tracker: self.clone(),
            foreground: false,
            cancellable_id: None,
        })
    }

    pub(in crate::runtime_data) fn begin_cancellable_operation(
        self: &Arc<Self>,
        cancellation: CancellationToken,
    ) -> Option<ReadGuard> {
        let mut reads = self
            .reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !reads.accepting {
            return None;
        }
        let id = reads.next_cancellable_id;
        reads.next_cancellable_id = reads.next_cancellable_id.wrapping_add(1);
        reads.active += 1;
        reads.cancellable.insert(id, cancellation);
        Some(ReadGuard {
            tracker: self.clone(),
            foreground: false,
            cancellable_id: Some(id),
        })
    }

    pub(super) async fn wait_for_capacity(&self) -> bool {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let (accepting, has_capacity) = {
                let reads = self
                    .reads
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                (reads.accepting, reads.foreground < MAX_ACTIVE_READS)
            };
            if !accepting {
                return false;
            }
            if has_capacity {
                return true;
            }
            changed.await;
        }
    }

    pub(super) async fn close_and_drain(&self) {
        let cancellations = {
            let mut reads = self
                .reads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            reads.accepting = false;
            reads.cancellable.values().cloned().collect::<Vec<_>>()
        };
        for cancellation in cancellations {
            cancellation.cancel();
        }
        self.changed.notify_waiters();
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let drained = {
                let reads = self
                    .reads
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                reads.active == 0
            };
            if drained {
                return;
            }
            changed.await;
        }
    }
}

pub(in crate::runtime_data) struct ReadGuard {
    tracker: Arc<ReadTracker>,
    foreground: bool,
    cancellable_id: Option<u64>,
}

impl Drop for ReadGuard {
    fn drop(&mut self) {
        let mut reads = self
            .tracker
            .reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(id) = self.cancellable_id {
            reads.cancellable.remove(&id);
        }
        reads.active -= 1;
        if self.foreground {
            reads.foreground -= 1;
        }
        // Every waiter rechecks under the lock. Waking one is not enough: a capacity waiter reserves
        // nothing, so it could take the only wake and leave a load asleep beside a free slot.
        self.tracker.changed.notify_waiters();
    }
}
