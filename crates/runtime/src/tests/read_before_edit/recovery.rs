use super::*;

#[tokio::test]
async fn patches_preflight_every_existing_target_and_recover_after_fresh_reads() {
    let patch = "*** Begin Patch\n*** Add File: created.txt\n+created\n*** Update File: notes.txt\n@@\n-before\n+after\n*** Delete File: other.txt\n*** End Patch";
    let fixture = FileToolsFixture::new(
        "before\n",
        vec![
            tool_turn(
                "read-notes",
                "project.read_file",
                serde_json::json!({"path":"notes.txt"}),
            ),
            text_turn("read notes"),
            tool_turn(
                "unread-target",
                "project.apply_patch",
                serde_json::json!({"patch":patch}),
            ),
            text_turn("denied"),
            tool_turn(
                "read-other",
                "project.read_file",
                serde_json::json!({"path":"other.txt"}),
            ),
            text_turn("read other"),
            tool_turn(
                "stale-target",
                "project.apply_patch",
                serde_json::json!({"patch":patch}),
            ),
            text_turn("stale"),
            tool_turn(
                "fresh-other",
                "project.read_file",
                serde_json::json!({"path":"other.txt"}),
            ),
            tool_turn(
                "recovered",
                "project.apply_patch",
                serde_json::json!({"patch":patch}),
            ),
            tool_turn(
                "edit-after-patch",
                "project.edit",
                serde_json::json!({"path":"notes.txt", "old_string":"after", "new_string":"final"}),
            ),
            text_turn("done"),
        ],
    )
    .await;
    fixture.generate(fixture.seat, fixture.task).await;
    fixture.generate(fixture.seat, fixture.task).await;
    assert!(
        matches!(fixture.outcome("unread-target"), ToolOutcome::Error { code, .. } if code == "read_required")
    );
    let project_root = fixture.root.path().join("project");
    assert!(!project_root.join("created.txt").exists());
    assert_eq!(
        fs::read_to_string(project_root.join("notes.txt")).unwrap(),
        "before\n"
    );
    assert_eq!(
        fs::read_to_string(project_root.join("other.txt")).unwrap(),
        "unrelated"
    );
    fixture.generate(fixture.seat, fixture.task).await;
    fs::write(project_root.join("other.txt"), "external\n").unwrap();
    fixture.generate(fixture.seat, fixture.task).await;
    assert!(
        matches!(fixture.outcome("stale-target"), ToolOutcome::Error { code, .. } if code == "file_changed")
    );
    assert!(!project_root.join("created.txt").exists());
    assert_eq!(
        fs::read_to_string(project_root.join("notes.txt")).unwrap(),
        "before\n"
    );
    assert_eq!(
        fs::read_to_string(project_root.join("other.txt")).unwrap(),
        "external\n"
    );
    fixture.generate(fixture.seat, fixture.task).await;
    assert!(matches!(
        fixture.outcome("recovered"),
        ToolOutcome::Success { .. }
    ));
    assert!(matches!(
        fixture.outcome("edit-after-patch"),
        ToolOutcome::Success { .. }
    ));
    assert_eq!(
        fs::read_to_string(project_root.join("created.txt")).unwrap(),
        "created\n"
    );
    assert_eq!(
        fs::read_to_string(project_root.join("notes.txt")).unwrap(),
        "final\n"
    );
    assert!(!project_root.join("other.txt").exists());
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn a_partial_patch_retains_the_uncertain_path_and_never_installs_later_paths() {
    let patch = "*** Begin Patch\n*** Update File: notes.txt\n@@\n-before\n+first\n*** Update File: other.txt\n@@\n-unrelated\n+second\n*** Add File: later.txt\n+later\n*** End Patch";
    let retry = "*** Begin Patch\n*** Update File: other.txt\n@@\n-second\n+recovered\n*** Add File: later.txt\n+later\n*** End Patch";
    let fixture = FileToolsFixture::new(
        "before\n",
        vec![
            tool_turn(
                "read-notes",
                "project.read_file",
                serde_json::json!({"path":"notes.txt"}),
            ),
            tool_turn(
                "read-other",
                "project.read_file",
                serde_json::json!({"path":"other.txt"}),
            ),
            text_turn("read done"),
            tool_turn(
                "partial",
                "project.apply_patch",
                serde_json::json!({"patch":patch}),
            ),
            text_turn("partial done"),
            tool_turn(
                "retry",
                "project.apply_patch",
                serde_json::json!({"patch":retry}),
            ),
            tool_turn(
                "read-again",
                "project.read_file",
                serde_json::json!({"path":"other.txt"}),
            ),
            text_turn("blocked"),
        ],
    )
    .await;
    fixture.generate(fixture.seat, fixture.task).await;
    let connection = rusqlite::Connection::open(fixture.root.path().join("store.sqlite")).unwrap();
    connection.execute_batch("CREATE TRIGGER fail_second_snapshot BEFORE UPDATE OF after_hash ON project_mutation_snapshots WHEN OLD.path='other.txt' BEGIN SELECT RAISE(ABORT, 'injected second completion failure'); END;").unwrap();
    fixture.generate(fixture.seat, fixture.task).await;
    assert!(
        matches!(fixture.outcome("partial"), ToolOutcome::Error { code, message } if code == "outcome_unknown" && message.contains("notes.txt") && message.contains("other.txt") && !message.contains("later.txt"))
    );
    let evidence: Vec<(String, String, Vec<u8>, Option<String>)> = connection.prepare("SELECT path,state,before_bytes,after_hash FROM project_mutation_snapshots ORDER BY path").unwrap().query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))).unwrap().collect::<Result<_, _>>().unwrap();
    assert_eq!(
        evidence.len(),
        2,
        "discard only the uninstalled later capture"
    );
    assert_eq!(
        evidence[0],
        (
            "notes.txt".into(),
            "installed".into(),
            b"before\n".to_vec(),
            Some(ContentHash::sha256(b"first\n").as_str().into())
        )
    );
    assert_eq!(
        evidence[1],
        (
            "other.txt".into(),
            "pending".into(),
            b"unrelated".to_vec(),
            None
        )
    );
    connection
        .execute_batch("DROP TRIGGER fail_second_snapshot;")
        .unwrap();
    fixture.generate(fixture.seat, fixture.task).await;
    for call in ["retry", "read-again"] {
        assert!(
            matches!(fixture.outcome(call), ToolOutcome::Error { code, .. } if code == "recovery_required")
        );
    }
    let retained: Vec<(String, String, Vec<u8>, Option<String>)> = connection.prepare("SELECT path,state,before_bytes,after_hash FROM project_mutation_snapshots ORDER BY path").unwrap().query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))).unwrap().collect::<Result<_, _>>().unwrap();
    assert_eq!(retained, evidence);
    let project_root = fixture.root.path().join("project");
    assert_eq!(
        fs::read_to_string(project_root.join("notes.txt")).unwrap(),
        "first\n"
    );
    assert_eq!(
        fs::read_to_string(project_root.join("other.txt")).unwrap(),
        "second\n"
    );
    assert!(!project_root.join("later.txt").exists());
    assert_eq!(
        fixture.provider.request_count(),
        8,
        "no replay after partial installation"
    );
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn pinned_instruction_metadata_failure_keeps_the_source_pin_and_pending_evidence() {
    let fixture = FileToolsFixture::uncreated(
        "before",
        vec![
            tool_turn(
                "read",
                "project.read_file",
                serde_json::json!({"path":"notes.txt"}),
            ),
            text_turn("read done"),
            tool_turn(
                "uncertain",
                "project.update_lead_seat_instructions",
                serde_json::json!({"instructions":"new instructions"}),
            ),
            text_turn("update done"),
            tool_turn(
                "retry",
                "project.update_lead_seat_instructions",
                serde_json::json!({"instructions":"blind retry"}),
            ),
            tool_turn(
                "read-again",
                "project.read_file",
                serde_json::json!({"path":"notes.txt"}),
            ),
            text_turn("blocked"),
        ],
    );
    let project_root = fixture.root.path().join("project");
    fs::create_dir(project_root.join(".hull")).unwrap();
    fs::write(
        project_root.join(".hull/project.json"),
        serde_json::to_vec(&serde_json::json!({
            "version":1, "project":{"id":fixture.project, "name":"Portable fixture"},
            "project_lead_seat_id":fixture.seat,
            "seats":[{"id":fixture.seat,"name":"Lead","role":"lead","instructions":"notes.txt"}]
        }))
        .unwrap(),
    )
    .unwrap();
    assert!(
        fixture
            .runtime
            .import_project_folder(project_root.clone())
            .await
            .unwrap()
            .is_some()
    );
    fixture
        .runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project: fixture.project,
            task: fixture.task,
            title: "update instructions".into(),
            queue_item: QueueItemId::new(),
            owner: fixture.seat,
        })
        .await
        .unwrap();
    fixture.generate(fixture.seat, fixture.task).await;
    let connection = rusqlite::Connection::open(fixture.root.path().join("store.sqlite")).unwrap();
    connection.execute_batch("CREATE TRIGGER fail_instruction_metadata BEFORE UPDATE OF content_hash ON portable_definition_sources BEGIN SELECT RAISE(ABORT, 'injected source metadata failure'); END;").unwrap();
    fixture.generate(fixture.seat, fixture.task).await;
    assert!(
        matches!(fixture.outcome("uncertain"), ToolOutcome::Error { code, .. } if code == "outcome_unknown")
    );
    assert_eq!(
        fs::read_to_string(project_root.join("notes.txt")).unwrap(),
        "before",
        "the existing hash-checked compensation restores the pinned source"
    );
    let source_hash: String = connection.query_row("SELECT content_hash FROM portable_definition_sources WHERE entity_kind='seat' AND path='notes.txt'", [], |row| row.get(0)).unwrap();
    assert_eq!(source_hash, ContentHash::sha256(b"before").as_str());
    connection
        .execute_batch("DROP TRIGGER fail_instruction_metadata;")
        .unwrap();
    fixture.generate(fixture.seat, fixture.task).await;
    for call in ["retry", "read-again"] {
        assert!(
            matches!(fixture.outcome(call), ToolOutcome::Error { code, .. } if code == "recovery_required")
        );
    }
    let evidence: (String, Vec<u8>, Option<String>) = connection.query_row("SELECT state,before_bytes,after_hash FROM project_mutation_snapshots WHERE path='notes.txt'", [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).unwrap();
    assert_eq!(evidence, ("pending".into(), b"before".to_vec(), None));
    assert_eq!(
        fs::read_to_string(project_root.join("notes.txt")).unwrap(),
        "before"
    );
    assert_eq!(
        fixture.provider.request_count(),
        7,
        "no replay of the failed metadata update"
    );
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn normalized_edits_stream_large_line_dense_files() {
    let prefix = "row  \r\n".repeat(160_000);
    let contents = format!("{prefix}needle  \r\nend\r\n");
    assert!(contents.len() > 1024 * 1024);
    let fixture = FileToolsFixture::new(&contents, vec![
        tool_turn("read", "project.read_file", serde_json::json!({"path":"notes.txt", "max_bytes":4})),
        tool_turn("normalized", "project.edit", serde_json::json!({"path":"notes.txt", "old_string":"needle\nend\n", "new_string":"done\n"})), text_turn("done"),
    ]).await;
    fixture.generate(fixture.seat, fixture.task).await;
    assert!(matches!(
        fixture.outcome("normalized"),
        ToolOutcome::Success { .. }
    ));
    assert_eq!(
        fs::read_to_string(fixture.root.path().join("project/notes.txt")).unwrap(),
        format!("{prefix}done\r\n")
    );
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
