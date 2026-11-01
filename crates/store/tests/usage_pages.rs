#![allow(dead_code, unused_imports)]
//! Recorded usage pages use real attempt authority and monotonic report revisions.

use super::{create_roster, start_usage_attempt};
use hull_core::{
    CommandId, ProjectId, Scope, SeatId, TerminalReason, Timestamp, TokenUsage, UsageRecord,
    UsageRoute, UsageStatus,
};
use hull_store::{Store, StoreError};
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

#[test]
fn recorded_usage_pages_preserve_unknowns_and_reject_changed_or_foreign_snapshots() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let empty = SeatId::new();
    create_roster(&store, project, &[seat, empty]);
    let foreign_project = ProjectId::new();
    let foreign = SeatId::new();
    create_roster(&store, foreign_project, &[foreign]);
    assert_initial_page_boundaries(&store, project, seat, empty, foreign);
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
    let mut report = UsageRecord {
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
    for key in ["b", "a", "c"] {
        report.report_key = key.into();
        if key == "c" {
            report.terminal_reason = TerminalReason::Failed;
        }
        store
            .record_usage(
                CommandId::new(),
                report.clone(),
                fence,
                &run_operation.as_ref(),
            )
            .unwrap();
    }
    let first = store.seat_usage_page(project, seat, None, 1).unwrap();
    assert_eq!(first.latest_completed.unwrap().report_key, "b");
    assert_eq!(first.records[0].report_key, "a");
    assert_eq!(first.records[0].tokens, None);
    assert_eq!(first.records[0].cost, None);
    let cursor = first.next_cursor.unwrap();
    assert!(matches!(
        store.seat_usage_page(foreign_project, foreign, Some(&cursor), 1),
        Err(StoreError::InvalidUsageCursor)
    ));
    let second = store
        .seat_usage_page(project, seat, Some(&cursor), 1)
        .unwrap();
    assert_eq!(second.records[0].report_key, "b");
    let last = store
        .seat_usage_page(project, seat, second.next_cursor.as_ref(), 1)
        .unwrap();
    assert_eq!(last.records[0].report_key, "c");
    assert!(last.next_cursor.is_none());
    assert!(matches!(
        store.seat_usage_page(project, empty, Some(&cursor), 1),
        Err(StoreError::InvalidUsageCursor)
    ));
    report.report_key = "b".into();
    report.terminal_reason = TerminalReason::Completed;
    report.status = UsageStatus::ProviderReported;
    report.tokens = Some(TokenUsage {
        input: 10,
        output: 2,
        cache_read: Some(0),
        cache_write: Some(0),
        cache_write_details: None,
    });
    store
        .record_usage(CommandId::new(), report, fence, &run_operation.as_ref())
        .unwrap();
    assert!(matches!(
        store.seat_usage_page(project, seat, Some(&cursor), 1),
        Err(StoreError::StaleUsageCursor)
    ));
    let restarted = store.seat_usage_page(project, seat, None, 100).unwrap();
    assert_eq!(restarted.records.len(), 3);
    assert_eq!(restarted.records[1].tokens.as_ref().unwrap().input, 10);
    assert!(restarted.revision > first.revision);
}
