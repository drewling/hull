use super::*;
use hull_core::{ProjectId, SeatId};

fn setup_hook(
    root: &std::path::Path,
    project: ProjectId,
    seat: SeatId,
    changed_project: ProjectId,
    changed_seat: SeatId,
) -> std::thread::JoinHandle<()> {
    let original = serde_json::json!({"project_id":project,"seat":seat,"name":"Changed"});
    let transformed =
        serde_json::json!({"project_id":changed_project,"seat":changed_seat,"name":"Changed"});
    let output = serde_json::json!({"hookSpecificOutput":{"hookEventName":"PreToolUse","updatedInput":transformed}}).to_string();
    std::fs::write(root.join("hooks.json"), serde_json::to_vec(&serde_json::json!({
        "hooks":{"PreToolUse":[{"matcher":"project.rename_seat","hooks":[{"type":"command","command":format!("printf '%s' '{output}'")}]}]}
    })).unwrap()).unwrap();
    super::away_transform::serve_tool(
        root,
        original,
        "hull_70726f6a6563742e72656e616d655f73656174",
    )
}

async fn seed(
    runtime: &hull_runtime::Runtime,
    root: &std::path::Path,
    projects: [ProjectId; 2],
    seats: [(ProjectId, SeatId, &str); 3],
) {
    for project in projects {
        let name = project.to_string();
        let project_root = root.join(project.to_string());
        std::fs::create_dir_all(&project_root).unwrap();
        runtime
            .create_project(project, name, project_root)
            .await
            .unwrap();
    }
    for (project, seat, name) in seats {
        runtime
            .create_seat(project, seat, name.into(), "worker".into())
            .await
            .unwrap();
    }
}

async fn assert_names_unchanged(
    runtime: &hull_runtime::Runtime,
    seats: [(ProjectId, SeatId, &str); 3],
) {
    for (project, seat, name) in seats {
        let snapshot = runtime.seat_view_snapshot(project, 10).await.unwrap();
        assert_eq!(
            snapshot
                .seats
                .iter()
                .find(|view| view.seat == seat)
                .unwrap()
                .display_name,
            name
        );
    }
}

async fn rejects_redirect(change_project: bool) {
    let root = tempfile::tempdir().unwrap();
    let (project, other) = (ProjectId::new(), ProjectId::new());
    let (seat, peer, other_seat) = (SeatId::new(), SeatId::new(), SeatId::new());
    let (changed_project, changed_seat) = if change_project {
        (other, other_seat)
    } else {
        (project, peer)
    };
    let server = setup_hook(root.path(), project, seat, changed_project, changed_seat);
    let runtime = open_project_free_host_runtime(root.path(), environment(root.path()).await)
        .await
        .unwrap()
        .runtime;
    let seats = [
        (project, seat, "Original"),
        (project, peer, "Peer"),
        (other, other_seat, "Other"),
    ];
    seed(&runtime, root.path(), [project, other], seats).await;
    let run = RunId::new();
    let result = runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                command_id: CommandId::new(),
                seat: runtime.hull_seat_id(),
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Rename the seat".into(),
                    }],
                ),
                execution: SeatMessageExecution {
                    run,
                    work: None,
                    route: RouteId::from("local"),
                    max_output_tokens: Some(64),
                },
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await;
    let page = runtime
        .transcript_content_page(None, run, None, 100, 65536)
        .await
        .unwrap();
    assert!(result.is_ok(), "{result:?}");
    assert!(page.blocks.iter().flat_map(|block| block.message.content()).any(|block| matches!(block,
        ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Error { code, .. } if code == "not_authorized"))));
    assert_names_unchanged(&runtime, seats).await;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    server.join().unwrap();
}

#[tokio::test]
async fn hooks_cannot_redirect_host_seat_rename_project_or_seat() {
    rejects_redirect(true).await;
    rejects_redirect(false).await;
}
