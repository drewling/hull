use hull_core::{CommandId, LearningControls, ModelScope, ModelStateRevision, UserModelId};
use hull_runtime::{Runtime, RuntimeError};
use hull_store::{Store, StoreError};

#[tokio::test]
async fn user_model_facade_reads_persisted_state_and_cas_updates_controls() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = Runtime::new(
        Store::open(directory.path().join("user-model.sqlite3")).unwrap(),
        directory.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    let model = UserModelId::new();
    let scope = ModelScope::OwnerGlobal;

    let initial = runtime
        .user_model_snapshot(model, scope.clone())
        .await
        .unwrap();
    assert_eq!(initial.model, model);
    assert_eq!(initial.scope, scope);
    assert!(!initial.controls.learn_enabled());
    assert!(!initial.controls.use_enabled());
    assert!(initial.active_revision.is_none());

    let evidence = runtime
        .user_model_evidence_page(model, scope.clone(), None, 10, 16 * 1024)
        .await
        .unwrap();
    assert_eq!(evidence.episodes.len(), 0);
    assert!(evidence.next.is_none());

    let sources = runtime
        .user_model_sources_page(model, scope.clone(), None, 10)
        .await
        .unwrap();
    assert_eq!(sources.sources.len(), 0);
    assert!(sources.next.is_none());

    runtime
        .set_user_model_controls(
            CommandId::new(),
            model,
            scope.clone(),
            ModelStateRevision::new(0),
            LearningControls::new(true, false),
        )
        .await
        .unwrap();

    let updated = runtime
        .user_model_snapshot(model, scope.clone())
        .await
        .unwrap();
    assert!(updated.controls.learn_enabled());
    assert!(!updated.controls.use_enabled());
    assert!(updated.state_revision.get() > initial.state_revision.get());

    let stale = runtime
        .set_user_model_controls(
            CommandId::new(),
            model,
            scope,
            ModelStateRevision::new(0),
            LearningControls::new(false, false),
        )
        .await;
    assert!(matches!(
        stale,
        Err(RuntimeError::Store(StoreError::RevisionConflict))
    ));
}
