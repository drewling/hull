use crate::{Runtime, ShutdownMode};
use hull_core::{Actor, ProjectId, RenameSeatInput, RunId, RunTarget, SeatId};
use hull_store::{NewRun, StoreError};

#[tokio::test]
async fn host_rename_rejects_a_forged_run_owner_without_mutation() {
    let root = tempfile::tempdir().unwrap();
    let runtime = Runtime::open_local(root.path()).await.unwrap();
    let project = ProjectId::new();
    let worker = SeatId::new();
    runtime
        .create_project(project, "Garden".into(), root.path().into())
        .await
        .unwrap();
    runtime
        .create_seat(project, worker, "Original".into(), "worker".into())
        .await
        .unwrap();
    let run = RunId::new();
    let hull = runtime.hull_seat_id();
    let wrong_owner = SeatId::new();
    let refused = runtime
        .store_call(move |store| {
            store.begin_run(&NewRun {
                id: run,
                target: RunTarget::Host,
                seat: hull,
                route_id: "hull-route".into(),
                model: "model".into(),
            })?;
            Ok(matches!(
                store.rename_seat_for_run_owner(
                    RenameSeatInput {
                        project,
                        seat: worker,
                        name: "Wrong".into(),
                        actor: Actor::Seat(wrong_owner),
                    },
                    run,
                    wrong_owner
                ),
                Err(StoreError::Work(hull_store::WorkErrorKind::WrongOwner))
            ))
        })
        .await
        .unwrap();
    assert!(
        refused,
        "a different owner must not use the recorded host run"
    );
    let roster = runtime.project_roster(project, 10).await.unwrap();
    assert_eq!(
        roster
            .seats
            .iter()
            .find(|seat| seat.id == worker)
            .unwrap()
            .name,
        "Original"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
