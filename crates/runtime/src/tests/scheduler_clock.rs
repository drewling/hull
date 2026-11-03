use super::*;
use futures_util::FutureExt;
use hull_core::{
    MissedRunPolicy, PinnedRoutineWork, Recurrence, RoutineDefinition, RoutineId, RoutineRevision,
};
use std::{future::Future, pin::Pin};

struct BoundaryClock {
    reads: AtomicUsize,
    sleeps: AtomicUsize,
}

impl SchedulerClock for BoundaryClock {
    fn now(&self) -> Timestamp {
        self.reads.fetch_add(1, Ordering::SeqCst);
        Timestamp::from_utc(chrono::DateTime::<chrono::Utc>::MAX_UTC)
    }

    fn sleep_until<'a>(&'a self, _: Timestamp) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        self.sleeps.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::pending())
    }
}

struct FixedClock {
    now: Timestamp,
    sleeps: AtomicUsize,
}

impl SchedulerClock for FixedClock {
    fn now(&self) -> Timestamp {
        self.now
    }

    fn sleep_until<'a>(&'a self, _: Timestamp) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        self.sleeps.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::pending())
    }
}

async fn exhausted_one_off(runtime: &Runtime) {
    let project = ProjectId::new();
    let seat = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "clock-boundary".into(),
            root: None,
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "scheduled-worker".into(),
            role: "worker".into(),
        })
        .await
        .unwrap();
    let authored = runtime
        .author_routine_input(project, "hi".into())
        .await
        .unwrap();
    let now = Timestamp::now();
    let routine = RoutineId::new();
    runtime
        .create_routine(CreateRoutineInput {
            command_id: CommandId::new(),
            scheduled_at: now,
            definition: RoutineDefinition {
                id: routine,
                revision: RoutineRevision::FIRST,
                scope: Scope::new(project, None, None).unwrap(),
                target: seat,
                work: PinnedRoutineWork {
                    outcome: "Reply".into(),
                    done_condition: "Reply recorded".into(),
                    payload: authored.payload,
                    source_revision: authored.source_revision,
                },
                recurrence: Recurrence::OneOff {
                    at: Timestamp::from_utc(now.as_utc() - chrono::Duration::days(2)),
                },
                enabled: true,
                missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
                paused_ranges: Vec::new(),
                next_due: None,
            },
        })
        .await
        .unwrap();
    let candidate = runtime
        .prepare_scheduled_occurrence(project, routine, now)
        .await
        .unwrap()
        .expect("the old one-off produces a skipped admission");
    let admitted = runtime
        .admit_scheduled_occurrence(project, candidate)
        .await
        .unwrap();
    assert!(admitted.newly_created);
    assert_eq!(
        admitted.occurrence.disposition,
        hull_core::OccurrenceDisposition::Skipped {
            reason: hull_core::SkipReason::SupersededByCatchUp,
        }
    );
    let stored = runtime.routine(project, routine).await.unwrap().unwrap();
    assert!(stored.definition.enabled);
    assert!(stored.definition.next_due.is_none());
    assert_eq!(
        runtime
            .pending_wakes_due(project, now, 10)
            .await
            .unwrap()
            .len(),
        0
    );
}

#[tokio::test]
async fn scheduler_at_clock_limit_keeps_exhausted_routines_responsive_to_shutdown() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    exhausted_one_off(&runtime).await;
    // Drain the creation notification so this test controls the next scheduler wake.
    let _ = runtime
        .inner
        .routine_scheduler_changed
        .notified()
        .now_or_never();
    let clock = Arc::new(BoundaryClock {
        reads: AtomicUsize::new(0),
        sleeps: AtomicUsize::new(0),
    });
    runtime
        .start_routine_scheduler_with_clock(clock.clone())
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        while clock.reads.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
        // Wake a second scan through the actual scheduler notification path.
        runtime.inner.routine_scheduler_changed.notify_one();
        loop {
            let finished = runtime
                .inner
                .routine_scheduler_task
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .is_finished();
            if finished || clock.reads.load(Ordering::SeqCst) >= 2 {
                assert!(
                    !finished,
                    "scheduler must not panic at the host clock boundary"
                );
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    tokio::time::timeout(
        Duration::from_secs(2),
        runtime.shutdown(ShutdownMode::Drain),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(clock.reads.load(Ordering::SeqCst), 2, "no busy-loop rescan");
    assert_eq!(
        clock.sleeps.load(Ordering::SeqCst),
        0,
        "no fabricated deadline"
    );
}

#[tokio::test]
async fn reopened_runtime_admits_a_due_routine_once_across_repeated_scans() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let seat = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "routine-restart".into(),
            root: None,
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "scheduled-worker".into(),
            role: "worker".into(),
        })
        .await
        .unwrap();
    let authored = runtime
        .author_routine_input(project, "hi".into())
        .await
        .unwrap();
    let scheduled_at = Timestamp::now();
    let due = Timestamp::from_utc(scheduled_at.as_utc() + chrono::Duration::minutes(1));
    let routine = RoutineId::new();
    runtime
        .create_routine(CreateRoutineInput {
            command_id: CommandId::new(),
            scheduled_at,
            definition: RoutineDefinition {
                id: routine,
                revision: RoutineRevision::FIRST,
                scope: Scope::new(project, None, None).unwrap(),
                target: seat,
                work: PinnedRoutineWork {
                    outcome: "Reply".into(),
                    done_condition: "Reply recorded".into(),
                    payload: authored.payload,
                    source_revision: authored.source_revision,
                },
                recurrence: Recurrence::OneOff { at: due },
                enabled: true,
                missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
                paused_ranges: Vec::new(),
                next_due: None,
            },
        })
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let reopened = test_runtime(root.path());
    let now = Timestamp::from_utc(due.as_utc() + chrono::Duration::seconds(1));
    let clock = Arc::new(FixedClock {
        now,
        sleeps: AtomicUsize::new(0),
    });
    reopened
        .start_routine_scheduler_with_clock(clock.clone())
        .unwrap();

    tokio::time::timeout(Duration::from_secs(2), async {
        while clock.sleeps.load(Ordering::SeqCst) < 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let wakes = reopened.pending_wakes_due(project, now, 10).await.unwrap();
    assert_eq!(wakes.len(), 1, "the first completed scan admits one wake");

    reopened.inner.routine_scheduler_changed.notify_one();
    tokio::time::timeout(Duration::from_secs(2), async {
        while clock.sleeps.load(Ordering::SeqCst) < 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let wakes = reopened.pending_wakes_due(project, now, 10).await.unwrap();
    assert_eq!(
        wakes.len(),
        1,
        "a repeated scan must not admit another wake"
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}
