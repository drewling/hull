use hull_core::{
    CommandId, LearningControls, ModelScope, ModelStateRevision, SourcePermissions, UserModelId,
};
use hull_runtime::{ImportAdoptionPage, ImportAdoptionSelection, ImportParseError, Runtime};
use hull_store::Store;
use std::{fs, path::Path};

async fn enable_learning(
    runtime: &Runtime,
    model: UserModelId,
    scope: ModelScope,
) -> ModelStateRevision {
    let initial = runtime
        .user_model_snapshot(model, scope.clone())
        .await
        .unwrap();
    runtime
        .set_user_model_controls(
            CommandId::new(),
            model,
            scope.clone(),
            initial.state_revision,
            LearningControls::new(true, false),
        )
        .await
        .unwrap();
    runtime
        .user_model_snapshot(model, scope)
        .await
        .unwrap()
        .state_revision
}

fn decision_files(directory: &Path, count: usize) -> Vec<std::path::PathBuf> {
    (0..count)
        .map(|index| {
            let path = directory.join(format!("decision-{index}.jsonl"));
            fs::write(
                &path,
                format!(
                    "{{\"schema_version\":1,\"decision_id\":\"decision-{index}\",\"situation\":\"Question {index}?\",\"selection_or_correction\":\"keep-{index}\"}}\n"
                ),
            )
            .unwrap();
            path
        })
        .collect()
}

async fn preview_pages(runtime: &Runtime, paths: &[std::path::PathBuf]) -> Vec<ImportAdoptionPage> {
    let mut pages = Vec::new();
    for chunk in paths.chunks(5) {
        let page_paths = chunk.to_vec();
        let preview = runtime
            .preview_user_model_import(page_paths.clone())
            .await
            .unwrap();
        let selections = preview
            .sources()
            .iter()
            .map(|source| {
                let candidate = source.candidates().first().unwrap();
                ImportAdoptionSelection::new(
                    source.selection_index(),
                    vec![candidate.id().to_owned()],
                    SourcePermissions::new(true, false),
                )
            })
            .collect();
        pages.push(ImportAdoptionPage::new(page_paths, preview, selections));
    }
    pages
}

#[tokio::test]
async fn multi_page_import_rechecks_every_page_before_one_atomic_adoption() {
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
    let expected_state = enable_learning(&runtime, model, scope.clone()).await;
    let paths = decision_files(directory.path(), 6);
    let mut pages = preview_pages(&runtime, &paths).await;

    fs::write(
        &paths[5],
        "{\"schema_version\":1,\"decision_id\":\"changed\",\"situation\":\"Changed?\",\"selection_or_correction\":\"changed\"}\n",
    )
    .unwrap();
    let stale = runtime
        .adopt_user_model_import_pages(
            CommandId::new(),
            model,
            scope.clone(),
            expected_state,
            pages.clone(),
        )
        .await;
    assert!(matches!(
        stale,
        Err(hull_runtime::RuntimeError::UserModelImport(
            ImportParseError::ChangedSincePreview
        ))
    ));
    assert_eq!(
        runtime
            .user_model_evidence_page(model, scope.clone(), None, 10, 16 * 1024)
            .await
            .unwrap()
            .episodes
            .len(),
        0
    );

    let page_paths = vec![paths[5].clone()];
    let preview = runtime
        .preview_user_model_import(page_paths.clone())
        .await
        .unwrap();
    let candidate = preview.sources()[0].candidates()[0].id().to_owned();
    pages[1] = ImportAdoptionPage::new(
        page_paths,
        preview,
        vec![ImportAdoptionSelection::new(
            0,
            vec![candidate],
            SourcePermissions::new(true, false),
        )],
    );
    runtime
        .adopt_user_model_import_pages(
            CommandId::new(),
            model,
            scope.clone(),
            expected_state,
            pages,
        )
        .await
        .unwrap();
    let adopted = runtime
        .user_model_evidence_page(model, scope.clone(), None, 10, 16 * 1024)
        .await
        .unwrap();
    assert_eq!(adopted.episodes.len(), 6);
    assert_eq!(
        runtime
            .user_model_sources_page(model, scope, None, 10)
            .await
            .unwrap()
            .sources
            .len(),
        6
    );
}
