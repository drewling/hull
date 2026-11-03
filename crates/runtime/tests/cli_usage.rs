//! Actual CLI inspection works without provider configuration and does not admit work.

use super::cli_help::{command, durable_counts, fixture, succeeded};
use hull_core::{
    AttemptId, AttemptRouteSnapshot, CommandId, ContentHash, ProjectId, ProjectRelativePath,
    QueueItemId, RunContext, RunId, Scope, SeatId, SourceRevision, TaskId, TerminalReason,
    Timestamp, UsageRecord, UsageRoute, UsageStatus,
};
use hull_runtime::{RuntimeCommand, ShutdownMode, cli};
use hull_store::Store;
use serde_json::Value;
use std::path::Path;

fn seed_reports(data: &Path, project: ProjectId, seat: SeatId) {
    let store = Store::open(data.join("hull.sqlite")).unwrap();
    if let hull_store::RecoveryStart::Lease(lease) = store.begin_project_recovery(project).unwrap()
    {
        store.finish_project_recovery(lease).unwrap();
    }
    let operation = store.begin_project_operation(project).unwrap();
    let fence = store
        .acquire_owner(
            seat,
            "usage-fixture",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(1)),
            &operation.as_ref(),
        )
        .unwrap()
        .fence;
    let task = TaskId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Recorded usage fixture",
            QueueItemId::new(),
            seat,
        )
        .unwrap();
    let run = RunId::new();
    let source = SourceRevision::new(
        ProjectRelativePath::new("AGENTS.md").unwrap(),
        ContentHash::sha256(b"fixture"),
    );
    store
        .begin_run(
            CommandId::new(),
            RunContext::new(
                run,
                task,
                Scope::new(project, None, None).unwrap(),
                fence,
                vec![source.clone()],
            ),
            &operation.as_ref(),
        )
        .unwrap();
    let attempt = AttemptId::new();
    store
        .start_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptRouteSnapshot {
                provider: "fixture".into(),
                model: "fixture-model".into(),
                route: "fixture-route".into(),
                source_revision: source,
                credential_ref: None,
            },
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    for key in ["a", "b"] {
        store
            .record_usage(
                CommandId::new(),
                UsageRecord {
                    report_key: key.into(),
                    run,
                    attempt,
                    scope: Scope::new(project, None, None).unwrap(),
                    seat,
                    route: UsageRoute {
                        provider: "fixture".into(),
                        model: "fixture-model".into(),
                        price_catalog_revision: (key == "a").then_some("historical-catalog".into()),
                    },
                    tokens: Some(hull_core::TokenUsage {
                        input: 10,
                        output: 2,
                        cache_read: (key == "b").then_some(0),
                        cache_write: (key == "b").then_some(0),
                        cache_write_details: None,
                    }),
                    cost: (key == "b").then(|| hull_core::CostAmount {
                        micros: 100,
                        currency: hull_core::CurrencyCode::new("USD").unwrap(),
                    }),
                    status: UsageStatus::Estimated,
                    terminal_reason: TerminalReason::Completed,
                },
                fence,
                &operation.as_ref(),
            )
            .unwrap();
    }
}

fn assert_usage_records(first: &Value, last: &Value) {
    assert_eq!(first["page"]["records"].as_array().unwrap().len(), 1);
    assert_eq!(first["historical_cache_field_presence"], "unknown");
    assert_eq!(
        first["page"]["records"][0]["tokens"]["cache_read"],
        serde_json::Value::Null
    );
    assert_eq!(
        first["page"]["records"][0]["tokens"]["cache_write"],
        serde_json::Value::Null
    );
    assert_eq!(last["page"]["records"][0]["report_key"], "b");
    assert_eq!(
        last["page"]["records"][0]["tokens"]["cache_read"],
        serde_json::Value::Null
    );
    assert_eq!(
        last["page"]["records"][0]["tokens"]["cache_write"],
        serde_json::Value::Null
    );
    assert_eq!(last["page"]["latest_completed"]["report_key"], "b");
    assert_eq!(
        last["page"]["summary"]["tokens"]["cache_read"],
        serde_json::Value::Null
    );
    assert_eq!(
        last["page"]["summary"]["tokens"]["cache_write"],
        serde_json::Value::Null
    );
    assert_eq!(last["page"]["records"][0]["cost"]["micros"], 100);
    assert_eq!(
        last["cache_metrics"]["estimated_savings_micros"],
        serde_json::Value::Null
    );
    assert_eq!(
        last["cache_metrics"]["legacy_ambiguity"],
        serde_json::Value::Bool(true)
    );
    assert_eq!(last["historical_cache_field_presence"], "unknown");
    assert!(last["page"]["next_cursor"].is_null());
}

fn assert_usage_text(text: &str, continuation: &str) {
    for expected in [
        "Older versions saved omitted cache counts as zero",
        "legacy zero values cannot be distinguished",
        "those reports are excluded from cache metrics",
        "Recorded cost estimates may treat omitted cache counters as zero; cache metrics require reported counters",
        "not invoice or subscription charges",
        "historical-catalog",
        "Recorded tokens:",
        "Seat cache metrics across recorded reports",
        "Cache read: Not reported",
        "Cache write: Not reported",
        "Cache hit rate: Not reported",
        "Tokens saved: Not reported",
        "Cost not shown:",
        "More records. Continue with --after",
    ] {
        assert!(text.contains(expected), "missing {expected}: {text}");
    }
    assert!(continuation.contains("Cache read: Not reported"));
    assert!(continuation.contains("Cache write: Not reported"));
    assert_eq!(text.matches("Cost not shown:").count(), 1);
}

#[tokio::test]
async fn recorded_usage_cli_is_local_paginated_truthful_and_project_authorized() {
    let root = fixture();
    succeeded(&command(root.path()).args(["-p", "/help"]).output().unwrap());
    let data = root.path().join("data");
    let (runtime, project) = cli::open_help_runtime(&data).await.unwrap();
    let seat = SeatId::new();
    let foreign_project = ProjectId::new();
    let foreign = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project: foreign_project,
            name: "Other".into(),
            root: None,
        })
        .await
        .unwrap();
    for (project, seat) in [(project, seat), (foreign_project, foreign)] {
        runtime
            .submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat,
                name: "Reader".into(),
                role: "worker".into(),
            })
            .await
            .unwrap();
    }
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    let seat_text = seat.to_string();
    let empty = command(root.path())
        .args(["seat", &seat_text, "usage", "--json"])
        .output()
        .unwrap();
    let empty: Value = serde_json::from_str(succeeded(&empty)).unwrap();
    assert_eq!(empty["page"]["records"], serde_json::json!([]));
    assert_eq!(empty["per_turn_completeness"], "unknown");
    seed_reports(&data, project, seat);
    let before = durable_counts(root.path());
    let output = command(root.path())
        .args(["seat", &seat_text, "usage", "--limit", "1", "--json"])
        .output()
        .unwrap();
    let first: Value = serde_json::from_str(succeeded(&output)).unwrap();
    let cursor = first["page"]["next_cursor"].to_string();
    let output = command(root.path())
        .args(["seat", &seat_text, "usage", "--after", &cursor, "--json"])
        .output()
        .unwrap();
    let last: Value = serde_json::from_str(succeeded(&output)).unwrap();
    assert_usage_records(&first, &last);
    let output = command(root.path())
        .args(["seat", &seat_text, "usage", "--limit", "1"])
        .output()
        .unwrap();
    let text = succeeded(&output);
    let continuation = command(root.path())
        .args(["seat", &seat_text, "usage", "--after", &cursor])
        .output()
        .unwrap();
    assert_usage_text(text, succeeded(&continuation));
    let denied = command(root.path())
        .args(["seat", &foreign.to_string(), "usage", "--json"])
        .output()
        .unwrap();
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("seat does not belong"));
    assert_eq!(
        before,
        durable_counts(root.path()),
        "inspection must not create work or journal events"
    );
}
