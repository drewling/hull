//! Recorded usage pages preserve unknown amounts across pages.

use super::{create_roster, start_usage_attempt};
use hull_core::{
    CommandId, ProjectId, Scope, SeatId, TerminalReason, UsageRecord, UsageRoute, UsageStatus,
};
use hull_store::Store;
use tempfile::TempDir;

#[test]
fn recorded_usage_pages_preserve_unknowns() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    create_roster(&store, project, &[seat]);
    let (run, attempt) = start_usage_attempt(&store, project, seat);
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
            .record_usage(CommandId::new(), report.clone(), seat)
            .unwrap();
    }
    let first = store.seat_usage_page(project, seat, None, 1).unwrap();
    assert_eq!(first.latest_completed.unwrap().report_key, "b");
    assert_eq!(first.records[0].report_key, "a");
    assert_eq!(first.records[0].tokens, None);
    assert_eq!(first.records[0].cost, None);
    let cursor = first.next_cursor.unwrap();
    let second = store
        .seat_usage_page(project, seat, Some(&cursor), 1)
        .unwrap();
    assert_eq!(second.records[0].report_key, "b");
    let last = store
        .seat_usage_page(project, seat, second.next_cursor.as_ref(), 1)
        .unwrap();
    assert_eq!(last.records[0].report_key, "c");
    assert!(last.next_cursor.is_none());
}
