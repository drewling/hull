use super::*;
use hull_core::Timestamp;
use hull_core::{WorkDismissalIdentity, WorkDismissalKind};
use std::collections::{HashMap, HashSet};

/// Dismissal writes are durable data changes, so every open Inbox and Project Home can reload.
#[tokio::test]
async fn work_dismissals_notify_their_host_and_project_scopes() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    runtime
        .create_project(project, "Dismissals".into(), root.path().into())
        .await
        .unwrap();
    let mut changes = runtime.subscribe_changes();

    runtime
        .set_work_dismissals(
            None,
            HashSet::from([WorkDismissalIdentity {
                work_id: "host-decision".into(),
                revision: 1,
            }]),
            WorkDismissalKind::Inbox,
            true,
        )
        .await
        .unwrap();
    assert_eq!(
        changes.recv().await.unwrap(),
        RuntimeChange::Data {
            project: None,
            decision: None,
        }
    );

    runtime
        .set_work_dismissals(
            Some(project),
            HashSet::from([WorkDismissalIdentity {
                work_id: "delivered-task".into(),
                revision: 2,
            }]),
            WorkDismissalKind::Delivered,
            true,
        )
        .await
        .unwrap();
    assert_eq!(
        changes.recv().await.unwrap(),
        RuntimeChange::Data {
            project: Some(project),
            decision: None,
        }
    );

    runtime
        .dismiss_delivered_through(project, Timestamp::now())
        .await
        .unwrap();
    assert_eq!(
        changes.recv().await.unwrap(),
        RuntimeChange::Data {
            project: Some(project),
            decision: None,
        }
    );

    runtime
        .import_legacy_work_dismissals(HashSet::new(), HashMap::new())
        .await
        .unwrap();
    assert_eq!(
        changes.recv().await.unwrap(),
        RuntimeChange::Data {
            project: None,
            decision: None,
        }
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
