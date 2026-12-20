use super::*;
use crate::tests::canonical_tempfile as tempfile;

#[test]
fn system_instruction_limit_counts_every_system_message_and_names_source_files() {
    let layers = vec![layer(
        PromptLayerKind::ProjectInstructions,
        Some("AGENTS.md".into()),
        "source".into(),
        false,
    )];
    let messages = vec![
        Message::from_text(Role::System, "built-in"),
        Message::from_text(Role::System, "source"),
        Message::from_text(Role::System, "saved summary"),
    ];

    assert!(system_instruction_limit_error(&messages, &layers, 29).is_none());
    assert!(matches!(
        system_instruction_limit_error(&messages, &layers, 28),
        Some(RuntimeError::SystemInstructionsExceedLimit { detail, limit: 28 }) if detail == "Shorten AGENTS.md."
    ));
}

#[test]
fn system_instruction_limit_does_not_blame_a_file_when_there_is_none() {
    let messages = vec![Message::from_text(Role::System, "saved system context")];
    assert!(matches!(
        system_instruction_limit_error(&messages, &[], 1),
        Some(RuntimeError::SystemInstructionsExceedLimit { detail, limit: 1 })
            if detail == "Clear earlier system context or shorten saved instructions."
    ));
}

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
    let mut budget = InstructionLoading::default();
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

/// Instructions earlier files already used, so one file within the per-file bound reaches the
/// combined budget.
const SPENT: usize = 1_000;
const REMAINING: usize = MAX_INSTRUCTION_BYTES - SPENT;

#[tokio::test]
async fn instruction_files_obey_combined_byte_budget_and_pinned_hash() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("seat.md");
    let content = format!("{}end", "x".repeat(REMAINING));
    tokio::fs::write(&path, content.as_bytes()).await.unwrap();
    let mut budget = SPENT;
    let loaded = read_instruction_file(path.clone(), None, &mut budget)
        .await
        .unwrap();
    assert!(loaded.truncated);
    assert_eq!(loaded.text.len(), REMAINING);
    assert_eq!(budget, MAX_INSTRUCTION_BYTES);

    let seat_path = hull_core::ProjectRelativePath::new("seat.md").unwrap();
    let expected = ContentHash::sha256(content.as_bytes());
    let mut pinned_budget = InstructionLoading {
        bytes: SPENT,
        ..InstructionLoading::default()
    };
    let loaded =
        load_project_instruction_source(root.path(), &seat_path, &expected, &mut pinned_budget)
            .await
            .unwrap();
    assert!(loaded.truncated);
    assert_eq!(loaded.text.len(), REMAINING);

    let changed_tail = format!("{}new", "x".repeat(REMAINING));
    tokio::fs::write(&path, changed_tail.as_bytes())
        .await
        .unwrap();
    let mut stale_budget = InstructionLoading {
        bytes: SPENT,
        ..InstructionLoading::default()
    };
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
    let content = format!("{}é", "x".repeat(REMAINING - 1));
    tokio::fs::write(&path, content.as_bytes()).await.unwrap();
    let loaded = read_instruction_file(path.clone(), None, &mut { SPENT })
        .await
        .unwrap();
    assert!(loaded.truncated);
    assert_eq!(loaded.text.len(), REMAINING - 1);

    let mut invalid = vec![b'x'; REMAINING + 1];
    invalid[1] = 0xff;
    tokio::fs::write(&path, invalid).await.unwrap();
    assert!(matches!(
        read_instruction_file(path, None, &mut { SPENT }).await,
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
        Some((&canonical_root, &canonical_root)),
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

#[tokio::test]
async fn registered_root_instructions_apply_to_added_project_folders() {
    let project = tempfile::tempdir().unwrap();
    let additional = tempfile::tempdir().unwrap();
    tokio::fs::write(project.path().join("AGENTS.md"), "shared project rule")
        .await
        .unwrap();
    tokio::fs::write(additional.path().join("AGENTS.md"), "added folder rule")
        .await
        .unwrap();
    let project_root = tokio::fs::canonicalize(project.path()).await.unwrap();
    let additional_root = tokio::fs::canonicalize(additional.path()).await.unwrap();

    let loaded = load_prompt_instructions(
        Some(&project_root),
        Some((&additional_root, &additional_root)),
        None,
        None,
    )
    .await
    .unwrap();

    assert_eq!(
        loaded
            .layers
            .iter()
            .map(|layer| layer.content.as_str())
            .collect::<Vec<_>>(),
        ["shared project rule", "added folder rule"]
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
    let mut budget = InstructionLoading::default();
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
    let folders = hull_core::ProjectFolders::new(root.path().canonicalize().unwrap(), Vec::new());
    let missing = ProjectRelativePath::new("missing-directory").unwrap();
    assert!(matches!(
        resolve_working_directory(&folders, Some(&missing)).await,
        Err(RuntimeError::ContextSourceUnavailableCause(_) | RuntimeError::ContextSourceUnavailable)
    ));

    let linked = root.path().join("linked");
    tokio::fs::symlink(outside.path(), &linked).await.unwrap();
    let relative = ProjectRelativePath::new("linked").unwrap();

    assert!(matches!(
        resolve_working_directory(&folders, Some(&relative)).await,
        Err(RuntimeError::ContextSourceUnavailable)
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn same_physical_instruction_is_loaded_once_across_ancestors() {
    let root = tempfile::tempdir().unwrap();
    let root = tokio::fs::canonicalize(root.path()).await.unwrap();
    tokio::fs::create_dir(root.join("sub")).await.unwrap();
    tokio::fs::write(root.join("AGENTS.md"), "unique rule")
        .await
        .unwrap();
    std::os::unix::fs::symlink(root.join("AGENTS.md"), root.join("sub/AGENTS.md")).unwrap();
    let loaded =
        load_prompt_instructions(Some(&root), Some((&root, &root.join("sub"))), None, None)
            .await
            .unwrap();
    assert_eq!(
        loaded
            .layers
            .iter()
            .filter(|layer| layer.content == "unique rule")
            .count(),
        1
    );
    std::fs::remove_file(root.join("sub/AGENTS.md")).unwrap();
    std::fs::hard_link(root.join("AGENTS.md"), root.join("sub/AGENTS.md")).unwrap();
    let loaded =
        load_prompt_instructions(Some(&root), Some((&root, &root.join("sub"))), None, None)
            .await
            .unwrap();
    assert_eq!(
        loaded
            .layers
            .iter()
            .filter(|layer| layer.content == "unique rule")
            .count(),
        1
    );
    std::fs::remove_file(root.join("sub/AGENTS.md")).unwrap();
    std::fs::write(root.join("sub/AGENTS.md"), "unique rule").unwrap();
    let loaded =
        load_prompt_instructions(Some(&root), Some((&root, &root.join("sub"))), None, None)
            .await
            .unwrap();
    assert_eq!(
        loaded
            .layers
            .iter()
            .filter(|layer| layer.content == "unique rule")
            .count(),
        2
    );
}

#[tokio::test]
async fn pinned_instruction_is_verified_and_not_loaded_twice() {
    let root = tempfile::tempdir().unwrap();
    let root = tokio::fs::canonicalize(root.path()).await.unwrap();
    tokio::fs::write(root.join("AGENTS.md"), "pinned rule")
        .await
        .unwrap();
    let source = SourceRevision::new(
        hull_core::ProjectRelativePath::new("AGENTS.md").unwrap(),
        ContentHash::sha256(b"pinned rule"),
    );
    let loaded = load_prompt_instructions(Some(&root), Some((&root, &root)), None, Some(&source))
        .await
        .unwrap();
    assert_eq!(
        loaded
            .layers
            .iter()
            .filter(|layer| layer.content == "pinned rule")
            .count(),
        1
    );
    tokio::fs::write(root.join("AGENTS.md"), "changed")
        .await
        .unwrap();
    assert!(
        load_prompt_instructions(Some(&root), Some((&root, &root)), None, Some(&source))
            .await
            .is_err()
    );
}
