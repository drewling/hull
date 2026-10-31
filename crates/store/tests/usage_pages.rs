//! Recorded usage pages use real attempt authority and monotonic report revisions.

use super::{create_roster, start_usage_attempt};
use hull_core::{
    CommandId, OwnerFence, ProjectId, Scope, SeatId, TerminalReason, Timestamp, TokenUsage,
    UsageRecord, UsageRoute, UsageStatus,
};
use hull_store::{ProjectOperationPermit, Store, StoreError};
use tempfile::TempDir;

fn assert_initial_page_boundaries(
    store: &Store,
    project: ProjectId,
    seat: SeatId,
    empty: SeatId,
    foreign: SeatId,
) {
    assert!(matches!(
        store.seat_usage_page(project, foreign, None, 1),
        Err(StoreError::SeatNotFound)
    ));
    let empty_page = store.seat_usage_page(project, empty, None, 1).unwrap();
    assert_eq!(empty_page.records, Vec::<UsageRecord>::new());
    assert!(empty_page.latest_completed.is_none());
    assert!(matches!(
        store.seat_usage_page(project, seat, None, 101),
        Err(StoreError::InvalidUsageCursor)
    ));
}

fn record_completed_report(store: &Store, project: ProjectId, seat: SeatId, report_key: &str) {
    let operation = store.begin_project_operation(project).unwrap();
    let fence = store
        .acquire_owner(
            seat,
            "usage-scope-reader",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(1)),
            &operation.as_ref(),
        )
        .unwrap()
        .fence;
    let (run, attempt, run_operation) = start_usage_attempt(store, project, seat, fence);
    let report = UsageRecord {
        report_key: report_key.into(),
        run,
        attempt,
        scope: Scope::new(project, None, None).unwrap(),
        seat,
        route: UsageRoute {
            provider: "anthropic".into(),
            model: "fixture-model".into(),
            price_catalog_revision: None,
        },
        tokens: None,
        cost: None,
        status: UsageStatus::Unknown,
        terminal_reason: TerminalReason::Completed,
    };
    store
        .record_usage(CommandId::new(), report, fence, &run_operation.as_ref())
        .unwrap();
}

struct UsageFixture {
    _directory: TempDir,
    store: Store,
    project: ProjectId,
    seat: SeatId,
    empty: SeatId,
    foreign_project: ProjectId,
    foreign: SeatId,
    _owner_operation: ProjectOperationPermit,
    fence: OwnerFence,
    run_operation: ProjectOperationPermit,
    report: UsageRecord,
}

impl UsageFixture {
    fn record(&self, report: UsageRecord) {
        self.store
            .record_usage(
                CommandId::new(),
                report,
                self.fence,
                &self.run_operation.as_ref(),
            )
            .unwrap();
    }
}

fn usage_fixture() -> UsageFixture {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let empty = SeatId::new();
    create_roster(&store, project, &[seat, empty]);
    let foreign_project = ProjectId::new();
    let foreign = SeatId::new();
    create_roster(&store, foreign_project, &[foreign]);
    let operation = store.begin_project_operation(project).unwrap();
    let fence = store
        .acquire_owner(
            seat,
            "usage-reader",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(1)),
            &operation.as_ref(),
        )
        .unwrap()
        .fence;
    let (run, attempt, run_operation) = start_usage_attempt(&store, project, seat, fence);
    let report = UsageRecord {
        report_key: "a".into(),
        run,
        attempt,
        scope: Scope::new(project, None, None).unwrap(),
        seat,
        route: UsageRoute {
            provider: "anthropic".into(),
            model: "fixture-model".into(),
            price_catalog_revision: None,
        },
        tokens: None,
        cost: None,
        status: UsageStatus::Unknown,
        terminal_reason: TerminalReason::Completed,
    };
    UsageFixture {
        _directory: directory,
        store,
        project,
        seat,
        empty,
        foreign_project,
        foreign,
        _owner_operation: operation,
        fence,
        run_operation,
        report,
    }
}

#[test]
fn recorded_usage_pages_preserve_unknowns_order_and_scope() {
    let fixture = usage_fixture();
    let UsageFixture {
        store,
        project,
        seat,
        empty,
        foreign_project,
        foreign,
        ..
    } = &fixture;
    assert_initial_page_boundaries(store, *project, *seat, *empty, *foreign);
    for key in ["c", "a", "b"] {
        let mut report = fixture.report.clone();
        report.report_key = key.into();
        fixture.record(report);
    }
    let mut failed_report = fixture.report.clone();
    failed_report.report_key = "d".into();
    failed_report.terminal_reason = TerminalReason::Failed;
    fixture.record(failed_report);
    record_completed_report(store, *project, *empty, "z");
    record_completed_report(store, *foreign_project, *foreign, "z");
    assert_eq!(
        store
            .seat_usage_page(*project, *seat, None, 1)
            .unwrap()
            .latest_completed
            .unwrap()
            .report_key,
        "c"
    );
    assert_eq!(
        store
            .seat_usage_page(*project, *empty, None, 1)
            .unwrap()
            .latest_completed
            .unwrap()
            .report_key,
        "z"
    );
    assert_eq!(
        store
            .seat_usage_page(*foreign_project, *foreign, None, 1)
            .unwrap()
            .latest_completed
            .unwrap()
            .report_key,
        "z"
    );
    let first = store.seat_usage_page(*project, *seat, None, 1).unwrap();
    assert_eq!(first.records[0].report_key, "a");
    assert_eq!(first.latest_completed.as_ref().unwrap().report_key, "c");
    assert_eq!(first.records[0].tokens, None);
    assert_eq!(first.records[0].cost, None);
    let cursor = first.next_cursor.unwrap();
    assert!(matches!(
        store.seat_usage_page(*foreign_project, *foreign, Some(&cursor), 1),
        Err(StoreError::InvalidUsageCursor)
    ));
    let second = store
        .seat_usage_page(*project, *seat, Some(&cursor), 1)
        .unwrap();
    assert_eq!(second.records[0].report_key, "b");
    let third = store
        .seat_usage_page(*project, *seat, second.next_cursor.as_ref(), 1)
        .unwrap();
    assert_eq!(third.records[0].report_key, "c");
    let last = store
        .seat_usage_page(*project, *seat, third.next_cursor.as_ref(), 1)
        .unwrap();
    assert_eq!(last.records[0].report_key, "d");
    assert!(last.next_cursor.is_none());
    assert!(matches!(
        store.seat_usage_page(*project, *empty, Some(&cursor), 1),
        Err(StoreError::InvalidUsageCursor)
    ));
}

#[test]
fn changed_usage_revisions_reject_old_cursors() {
    let fixture = usage_fixture();
    let UsageFixture {
        store,
        project,
        seat,
        ..
    } = &fixture;
    fixture.record(fixture.report.clone());
    let mut second_report = fixture.report.clone();
    second_report.report_key = "b".into();
    fixture.record(second_report);
    let first = store.seat_usage_page(*project, *seat, None, 1).unwrap();
    let cursor = first.next_cursor.unwrap();
    let mut report = fixture.report.clone();
    report.status = UsageStatus::ProviderReported;
    report.tokens = Some(TokenUsage {
        input: 10,
        output: 2,
        cache_read: Some(0),
        cache_write: Some(0),
        cache_write_details: None,
    });
    fixture.record(report);
    assert!(matches!(
        store.seat_usage_page(*project, *seat, Some(&cursor), 1),
        Err(StoreError::StaleUsageCursor)
    ));
    let restarted = store.seat_usage_page(*project, *seat, None, 100).unwrap();
    assert_eq!(restarted.records.len(), 2);
    assert_eq!(restarted.records[0].tokens.as_ref().unwrap().input, 10);
    assert_eq!(restarted.latest_completed.unwrap().report_key, "b");
    assert!(restarted.revision > first.revision);
}
