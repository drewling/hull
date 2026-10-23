use hull_core::{
    AttemptId, AttemptRouteSnapshot, CommandId, ContentHash, EffectId, OwnerFence, ProjectId,
    ProjectRelativePath, QueueItemId, RunContext, RunId, Scope, SeatId, SourceRevision, TaskId,
    Timestamp, ToolCallId,
};
use hull_store::{
    HumanControlLease, SeatLifecycleState, Store, StoreError, WakeFailure, WakeState,
};
use tempfile::TempDir;

fn open_store(directory: &TempDir) -> Store {
    Store::open(directory.path().join("hull.sqlite3")).expect("Store opens and migrates")
}

fn new_project(store: &Store) -> ProjectId {
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "F5b acceptance")
        .unwrap();
    project
}

fn task_with_owner(store: &Store, project: ProjectId, owner: SeatId) -> (TaskId, QueueItemId) {
    let task = TaskId::new();
    let item = QueueItemId::new();
    store
        .create_task(CommandId::new(), project, task, "F5b task", item, owner)
        .unwrap();
    (task, item)
}

fn lease(store: &Store, seat: SeatId) -> OwnerFence {
    store
        .acquire_owner(
            seat,
            "f5b-test",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )
        .unwrap()
        .fence
}

fn begin_run(store: &Store, project: ProjectId, task: TaskId, fence: OwnerFence) {
    let context = RunContext::new(
        RunId::new(),
        task,
        Scope::new(project, None, None).unwrap(),
        fence,
        vec![SourceRevision::new(
            ProjectRelativePath::new("instructions.md").unwrap(),
            ContentHash::sha256(b"source"),
        )],
    );
    store.begin_run(CommandId::new(), context).unwrap();
}

#[test]
fn startup_snapshot_is_project_scoped_bounded_and_survives_reopen() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let fence;
    {
        let store = Store::open(&database).unwrap();
        store
            .create_project(CommandId::new(), project, "snapshot")
            .unwrap();
        let (task, _) = task_with_owner(&store, project, seat);
        fence = lease(&store, seat);
        begin_run(&store, project, task, fence);
        store
            .set_seat_lifecycle(
                CommandId::new(),
                project,
                seat,
                0,
                SeatLifecycleState::IdlePending,
                Timestamp::now(),
                SourceRevision::new(
                    ProjectRelativePath::new("settings.json").unwrap(),
                    ContentHash::sha256(b"settings-v1"),
                ),
                fence,
            )
            .unwrap();
        let snapshot = store.startup_snapshot(project, 100).unwrap();
        assert_eq!(snapshot.project, project);
        assert_eq!(snapshot.runs.len(), 1);
        assert_eq!(snapshot.attempts.len(), 0);
        assert_eq!(snapshot.obligations.len(), 1);
        assert_eq!(snapshot.seats[0].state, SeatLifecycleState::IdlePending);
        assert!(snapshot.owners.iter().any(|owner| owner.fence == fence));
        assert!(matches!(
            store.startup_snapshot(project, 0),
            Err(StoreError::LimitExceeded)
        ));
    }
    let reopened = Store::open(database).unwrap();
    let snapshot = reopened.startup_snapshot(project, 100).unwrap();
    assert_eq!(snapshot.seats.len(), 1);
    assert_eq!(snapshot.seats[0].revision, 1);
    assert_eq!(snapshot.runs.len(), 1);
}

#[test]
fn wake_defer_is_idempotent_due_filtered_and_survives_reopen() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project;
    let wake;
    let command = CommandId::new();
    let due_at = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(10));
    {
        let store = Store::open(&database).unwrap();
        project = new_project(&store);
        let from = SeatId::new();
        let to = SeatId::new();
        let (task, source) = task_with_owner(&store, project, from);
        let fence = lease(&store, from);
        let successor = QueueItemId::new();
        store
            .handoff(CommandId::new(), task, source, successor, from, to, fence)
            .unwrap();
        wake = store.pending_wakes(project).unwrap()[0].id;
        let first = store
            .defer_wake(command, project, wake, 0, due_at, WakeFailure::Transient)
            .unwrap();
        let replay = store
            .defer_wake(command, project, wake, 0, due_at, WakeFailure::Transient)
            .unwrap();
        assert_eq!(first, replay);
        assert_eq!(
            store
                .pending_wakes_due(project, Timestamp::now(), 10)
                .unwrap(),
            Vec::new()
        );
        let pending = store.pending_wakes(project).unwrap();
        assert_eq!(pending[0].state, WakeState::Pending);
        assert_eq!(pending[0].attempts, 1);
        assert_eq!(pending[0].revision, 1);
        assert_eq!(pending[0].next_attempt_at, Some(due_at));
        assert_eq!(pending[0].last_failure, Some(WakeFailure::Transient));
        assert!(matches!(
            store.defer_wake(
                CommandId::new(),
                project,
                wake,
                0,
                due_at,
                WakeFailure::Transient,
            ),
            Err(StoreError::RevisionConflict)
        ));
        assert_eq!(store.pending_wakes(project).unwrap()[0].revision, 1);
    }
    let reopened = Store::open(database).unwrap();
    assert_eq!(
        reopened
            .pending_wakes_due(project, Timestamp::now(), 10)
            .unwrap()
            .len(),
        0
    );
    let due = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(11));
    let wakes = reopened.pending_wakes_due(project, due, 10).unwrap();
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[0].id, wake);
}

#[test]
#[allow(clippy::too_many_lines)]
fn lifecycle_human_lease_and_owner_validation_use_explicit_time() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = new_project(&store);
    let seat = SeatId::new();
    let (task, _) = task_with_owner(&store, project, seat);
    let fence = lease(&store, seat);
    begin_run(&store, project, task, fence);
    store
        .set_seat_lifecycle(
            CommandId::new(),
            project,
            seat,
            0,
            SeatLifecycleState::Awake,
            Timestamp::now(),
            SourceRevision::new(
                ProjectRelativePath::new("settings.json").unwrap(),
                ContentHash::sha256(b"settings"),
            ),
            fence,
        )
        .unwrap();
    let human_lease = HumanControlLease {
        project,
        seat,
        generation: fence.generation,
        control_revision: 1,
        expires_at: Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(1)),
    };
    let lease_command = CommandId::new();
    let lease_receipt = store
        .set_human_control_lease(lease_command, project, seat, 0, Some(human_lease.clone()))
        .unwrap();
    assert_eq!(
        store
            .set_human_control_lease(lease_command, project, seat, 0, Some(human_lease.clone()))
            .unwrap(),
        lease_receipt
    );
    assert_eq!(
        store
            .human_control_lease(project, seat, Timestamp::now())
            .unwrap(),
        Some(human_lease.clone())
    );
    store.validate_owner(fence, Timestamp::now()).unwrap();
    let expired_time = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(2));
    assert_eq!(
        store
            .human_control_lease(project, seat, expired_time)
            .unwrap(),
        None
    );
    let owner_expired_time = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(6));
    assert!(matches!(
        store.validate_owner(fence, owner_expired_time),
        Err(StoreError::StaleFence)
    ));
    let snapshot = store.startup_snapshot(project, 100).unwrap();
    assert_eq!(snapshot.seats[0].revision, 1);
    assert!(matches!(
        store.set_seat_lifecycle(
            CommandId::new(),
            project,
            seat,
            0,
            SeatLifecycleState::Dormant,
            Timestamp::now(),
            SourceRevision::new(
                ProjectRelativePath::new("settings.json").unwrap(),
                ContentHash::sha256(b"stale-settings"),
            ),
            fence,
        ),
        Err(StoreError::RevisionConflict)
    ));
    let revoke_command = CommandId::new();
    let revoke_receipt = store
        .set_human_control_lease(revoke_command, project, seat, 1, None)
        .unwrap();
    assert_eq!(
        store
            .set_human_control_lease(revoke_command, project, seat, 1, None)
            .unwrap(),
        revoke_receipt
    );
    assert_eq!(
        store
            .human_control_lease(project, seat, Timestamp::now())
            .unwrap(),
        None
    );
    let revoked = store.startup_snapshot(project, 100).unwrap();
    assert_eq!(revoked.human_control_leases.len(), 1);
    assert_eq!(revoked.human_control_leases[0].control_revision, 2);
    assert!(revoked.human_control_leases[0].revoked);
    assert_eq!(
        revoked.human_control_leases[0].generation,
        Some(fence.generation)
    );
    assert_eq!(revoked.human_control_leases[0].expires_at, None);
    assert!(matches!(
        store.set_human_control_lease(
            CommandId::new(),
            project,
            seat,
            1,
            Some(HumanControlLease {
                control_revision: 2,
                ..human_lease
            }),
        ),
        Err(StoreError::RevisionConflict)
    ));

    let never_leased_seat = SeatId::new();
    store
        .set_human_control_lease(CommandId::new(), project, never_leased_seat, 0, None)
        .unwrap();
    let tombstone = store
        .startup_snapshot(project, 100)
        .unwrap()
        .human_control_leases
        .into_iter()
        .find(|record| record.seat == never_leased_seat)
        .unwrap();
    assert_eq!(tombstone.generation, None);
    assert_eq!(tombstone.control_revision, 1);
    assert_eq!(tombstone.expires_at, None);
    assert!(tombstone.revoked);
}

#[test]
fn startup_snapshot_effect_loading_honors_remaining_global_budget() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = new_project(&store);
    let seat = SeatId::new();
    let (task, _) = task_with_owner(&store, project, seat);
    let fence = lease(&store, seat);
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"source"),
    );
    let context = RunContext::new(
        RunId::new(),
        task,
        Scope::new(project, None, None).unwrap(),
        fence,
        vec![source_revision.clone()],
    );
    let run = context.run;
    store.begin_run(CommandId::new(), context).unwrap();
    let attempt = AttemptId::new();
    store
        .start_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptRouteSnapshot {
                provider: "provider".to_owned(),
                route: "route".to_owned(),
                model: "model".to_owned(),
                source_revision,
                credential_ref: None,
            },
            fence,
        )
        .unwrap();
    for _ in 0..2 {
        store
            .record_effect_intent(
                CommandId::new(),
                run,
                attempt,
                EffectId::new(),
                ToolCallId::new(),
                "tool",
                ContentHash::sha256(b"arguments"),
                hull_core::ToolEffectClass::ConstrainedOrdinary,
                fence,
            )
            .unwrap();
    }
    // Run, attempt, obligation and owner use four records, leaving only one effect slot.
    assert!(matches!(
        store.startup_snapshot(project, 5),
        Err(StoreError::LimitExceeded)
    ));
}

#[test]
fn active_human_control_blocks_attempt_start() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = new_project(&store);
    let seat = SeatId::new();
    let (task, _) = task_with_owner(&store, project, seat);
    let fence = lease(&store, seat);
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"source"),
    );
    let context = RunContext::new(
        RunId::new(),
        task,
        Scope::new(project, None, None).unwrap(),
        fence,
        vec![source_revision.clone()],
    );
    let run = context.run;
    store.begin_run(CommandId::new(), context).unwrap();
    let lease = HumanControlLease {
        project,
        seat,
        generation: fence.generation,
        control_revision: 1,
        expires_at: Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(1)),
    };
    store
        .set_human_control_lease(CommandId::new(), project, seat, 0, Some(lease))
        .unwrap();
    assert!(matches!(
        store.start_attempt(
            CommandId::new(),
            run,
            AttemptId::new(),
            AttemptRouteSnapshot {
                provider: "provider".to_owned(),
                route: "route".to_owned(),
                model: "model".to_owned(),
                source_revision,
                credential_ref: None,
            },
            fence,
        ),
        Err(StoreError::HumanControlActive)
    ));
}

#[test]
fn active_human_control_blocks_effect_dispatch_atomically() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = new_project(&store);
    let seat = SeatId::new();
    let (task, _) = task_with_owner(&store, project, seat);
    let fence = lease(&store, seat);
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"source"),
    );
    let context = RunContext::new(
        RunId::new(),
        task,
        Scope::new(project, None, None).unwrap(),
        fence,
        vec![source_revision.clone()],
    );
    let run = context.run;
    store.begin_run(CommandId::new(), context).unwrap();
    let attempt = AttemptId::new();
    store
        .start_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptRouteSnapshot {
                provider: "provider".to_owned(),
                route: "route".to_owned(),
                model: "model".to_owned(),
                source_revision,
                credential_ref: None,
            },
            fence,
        )
        .unwrap();
    let effect = EffectId::new();
    store
        .record_effect_intent(
            CommandId::new(),
            run,
            attempt,
            effect,
            ToolCallId::new(),
            "tool",
            ContentHash::sha256(b"arguments"),
            hull_core::ToolEffectClass::ConstrainedOrdinary,
            fence,
        )
        .unwrap();
    store
        .set_human_control_lease(
            CommandId::new(),
            project,
            seat,
            0,
            Some(HumanControlLease {
                project,
                seat,
                generation: fence.generation,
                control_revision: 1,
                expires_at: Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(1)),
            }),
        )
        .unwrap();

    assert!(matches!(
        store.mark_effect_dispatched(CommandId::new(), effect, fence),
        Err(StoreError::HumanControlActive)
    ));
    assert_eq!(
        store.recovery_snapshot(project).unwrap().effects[0].state,
        hull_store::EffectState::Intent
    );
}

#[test]
fn wake_claim_is_rejected_before_retry_deadline_and_allowed_at_deadline() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = new_project(&store);
    let source_owner = SeatId::new();
    let target_owner = SeatId::new();
    let (task, source) = task_with_owner(&store, project, source_owner);
    let source_fence = lease(&store, source_owner);
    let successor = QueueItemId::new();
    store
        .handoff(
            CommandId::new(),
            task,
            source,
            successor,
            source_owner,
            target_owner,
            source_fence,
        )
        .unwrap();
    let wake = store.pending_wakes(project).unwrap()[0].id;
    let retry_at = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5));
    store
        .defer_wake(
            CommandId::new(),
            project,
            wake,
            0,
            retry_at,
            WakeFailure::Transient,
        )
        .unwrap();

    let before_deadline = Timestamp::from_utc(retry_at.as_utc() - chrono::Duration::seconds(1));
    assert!(matches!(
        store.claim_wake(
            CommandId::new(),
            project,
            wake,
            "f5b-test-before-retry-deadline",
            before_deadline,
            Timestamp::from_utc(before_deadline.as_utc() + chrono::Duration::minutes(1)),
        ),
        Err(StoreError::WakeNotEligible)
    ));
    assert_eq!(
        store.pending_wakes(project).unwrap()[0].next_attempt_at,
        Some(retry_at)
    );

    let claim = store
        .claim_wake(
            CommandId::new(),
            project,
            wake,
            "f5b-test-after-retry-deadline",
            retry_at,
            Timestamp::from_utc(retry_at.as_utc() + chrono::Duration::minutes(1)),
        )
        .unwrap();
    assert_eq!(claim.wake, wake);
    assert!(claim.newly_claimed);
}

#[test]
fn active_human_control_blocks_wake_claim_using_injected_clock() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = new_project(&store);
    let source_owner = SeatId::new();
    let target_owner = SeatId::new();
    let (task, source) = task_with_owner(&store, project, source_owner);
    let source_fence = lease(&store, source_owner);
    let successor = QueueItemId::new();
    store
        .handoff(
            CommandId::new(),
            task,
            source,
            successor,
            source_owner,
            target_owner,
            source_fence,
        )
        .unwrap();
    let wake = store.pending_wakes(project).unwrap()[0].id;
    let target_fence = lease(&store, target_owner);
    let now = Timestamp::from_utc(chrono::Utc::now() - chrono::Duration::days(30));
    store
        .set_human_control_lease(
            CommandId::new(),
            project,
            target_owner,
            0,
            Some(HumanControlLease {
                project,
                seat: target_owner,
                generation: target_fence.generation,
                control_revision: 1,
                expires_at: Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(1)),
            }),
        )
        .unwrap();

    assert!(matches!(
        store.claim_wake(
            CommandId::new(),
            project,
            wake,
            "f5b-test",
            now,
            Timestamp::from_utc(now.as_utc() + chrono::Duration::minutes(1)),
        ),
        Err(StoreError::HumanControlActive)
    ));
}
