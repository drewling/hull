use super::*;
use crate::tests::canonical_tempfile as tempfile;

#[cfg(unix)]
#[tokio::test]
async fn instruction_loaders_do_not_adopt_a_replaced_project_root() {
    use std::os::unix::fs::symlink;

    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    let outside = scratch.path().join("outside");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&outside).unwrap();
    let root = std::fs::canonicalize(&root).unwrap();
    std::fs::write(outside.join("AGENTS.md"), "outside secret").unwrap();
    std::fs::rename(&root, scratch.path().join("original")).unwrap();
    symlink(&outside, &root).unwrap();
    let mut budget = 0;
    assert!(
        load_instruction_path(&root.join("AGENTS.md"), &root, &mut budget)
            .await
            .is_err()
    );
    let relative = ProjectRelativePath::new("AGENTS.md").unwrap();
    assert!(
        load_project_instruction_source(
            &root,
            &relative,
            &ContentHash::sha256(b"outside secret"),
            &mut budget
        )
        .await
        .is_err()
    );
}

#[test]
fn environment_context_exposes_working_directory_revision_for_cas() {
    let environment = environment_layer(Some(Path::new("/project/apps/api")), 7);

    assert!(environment.contains("CWD: /project/apps/api"));
    assert!(environment.contains("CWD revision: 7"));
}

#[test]
fn prompt_layers_keep_stable_order_and_mark_local_counts_unavailable() {
    let seat = layer(PromptLayerKind::Seat, None, "seat".into(), false);
    let global = layer(
        PromptLayerKind::GlobalInstructions,
        None,
        "global".into(),
        false,
    );
    let project = layer(
        PromptLayerKind::ProjectInstructions,
        None,
        "project".into(),
        false,
    );
    let layers = ordered_layers(
        layer(PromptLayerKind::Base, None, "base".into(), false),
        vec![global, project, seat],
        Some("skills".into()),
        Some("environment".into()),
    );
    assert_eq!(
        layers.iter().map(|item| item.kind).collect::<Vec<_>>(),
        [
            PromptLayerKind::Base,
            PromptLayerKind::Seat,
            PromptLayerKind::Skills,
            PromptLayerKind::GlobalInstructions,
            PromptLayerKind::ProjectInstructions,
            PromptLayerKind::Environment,
        ]
    );
    assert!(matches!(
        layers[0].token_measurement,
        TokenMeasurement::Unavailable { .. }
    ));
}

#[tokio::test]
async fn instruction_files_obey_combined_byte_budget_and_pinned_hash() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("seat.md");
    let content = format!("{}end", "x".repeat(MAX_INSTRUCTION_BYTES));
    tokio::fs::write(&path, content.as_bytes()).await.unwrap();
    let mut budget = 0;
    let loaded = read_instruction_file(path.clone(), None, &mut budget)
        .await
        .unwrap();
    assert!(loaded.truncated);
    assert_eq!(loaded.text.len(), MAX_INSTRUCTION_BYTES);
    assert_eq!(budget, MAX_INSTRUCTION_BYTES);

    let seat_path = hull_core::ProjectRelativePath::new("seat.md").unwrap();
    let expected = ContentHash::sha256(content.as_bytes());
    let mut pinned_budget = 0;
    let loaded =
        load_project_instruction_source(root.path(), &seat_path, &expected, &mut pinned_budget)
            .await
            .unwrap();
    assert!(loaded.truncated);
    assert_eq!(loaded.text.len(), MAX_INSTRUCTION_BYTES);

    let changed_tail = format!("{}new", "x".repeat(MAX_INSTRUCTION_BYTES));
    tokio::fs::write(&path, changed_tail.as_bytes())
        .await
        .unwrap();
    let mut stale_budget = 0;
    assert!(matches!(
        load_project_instruction_source(root.path(), &seat_path, &expected, &mut stale_budget)
            .await,
        Err(RuntimeError::ContextSourceUnavailable)
    ));
}

#[tokio::test]
async fn instruction_truncation_preserves_utf8_without_hiding_malformed_bytes() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("AGENTS.md");
    let content = format!("{}é", "x".repeat(MAX_INSTRUCTION_BYTES - 1));
    tokio::fs::write(&path, content.as_bytes()).await.unwrap();
    let loaded = read_instruction_file(path.clone(), None, &mut 0)
        .await
        .unwrap();
    assert!(loaded.truncated);
    assert_eq!(loaded.text.len(), MAX_INSTRUCTION_BYTES - 1);

    let mut invalid = vec![b'x'; MAX_INSTRUCTION_BYTES + 1];
    invalid[1] = 0xff;
    tokio::fs::write(&path, invalid).await.unwrap();
    assert!(matches!(
        read_instruction_file(path, None, &mut 0).await,
        Err(RuntimeError::ContextSourceUnavailable)
    ));
}

#[tokio::test]
async fn global_hull_instructions_precede_project_fallback_with_conflict_notice() {
    let root = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    tokio::fs::write(root.path().join("AGENTS.md"), "project primary")
        .await
        .unwrap();
    tokio::fs::write(root.path().join("CLAUDE.md"), "ignored compatibility file")
        .await
        .unwrap();
    tokio::fs::write(data.path().join("AGENTS.md"), "global hull instructions")
        .await
        .unwrap();
    let canonical_root = tokio::fs::canonicalize(root.path()).await.unwrap();
    let loaded = load_prompt_instructions(
        Some(&canonical_root),
        Some(&canonical_root),
        Some(data.path()),
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        loaded
            .layers
            .iter()
            .map(|item| item.kind)
            .collect::<Vec<_>>(),
        [
            PromptLayerKind::GlobalInstructions,
            PromptLayerKind::ProjectInstructions,
        ]
    );
    assert_eq!(loaded.layers[0].content, "global hull instructions");
    assert_eq!(loaded.layers[1].content, "project primary");
    assert!(
        loaded
            .diagnostics
            .iter()
            .any(|message| message.contains("CLAUDE.md is ignored"))
    );
}

#[cfg(unix)]
#[tokio::test]
async fn pinned_seat_instruction_cannot_escape_project_root_through_symlink() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let path = root.path().join("seat.md");
    tokio::fs::write(outside.path().join("private.md"), "outside")
        .await
        .unwrap();
    tokio::fs::symlink(outside.path().join("private.md"), &path)
        .await
        .unwrap();
    let relative = hull_core::ProjectRelativePath::new("seat.md").unwrap();
    let expected = ContentHash::sha256(b"outside");
    let mut budget = 0;
    assert!(matches!(
        load_project_instruction_source(root.path(), &relative, &expected, &mut budget).await,
        Err(RuntimeError::ContextSourceUnavailable)
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn working_directory_resolution_rejects_invalid_saved_paths() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let missing = ProjectRelativePath::new("missing-directory").unwrap();
    assert!(matches!(
        resolve_working_directory(Some(root.path()), Some(&missing)).await,
        Err(RuntimeError::ContextSourceUnavailableCause(_) | RuntimeError::ContextSourceUnavailable)
    ));

    let linked = root.path().join("linked");
    tokio::fs::symlink(outside.path(), &linked).await.unwrap();
    let relative = ProjectRelativePath::new("linked").unwrap();

    assert!(matches!(
        resolve_working_directory(Some(root.path()), Some(&relative)).await,
        Err(RuntimeError::ContextSourceUnavailable)
    ));
}
