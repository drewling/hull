use super::*;
use serde_json::json;

type Call = (&'static str, serde_json::Value);

fn read(path: &str) -> Call {
    ("project.read_file", json!({"path": path}))
}

fn claim(path: &str) -> Call {
    ("project.claim_file", json!({"path": path}))
}

fn edit(path: &str) -> Call {
    (
        "project.edit",
        json!({"path": path, "old_string": "alpha", "new_string": "beta"}),
    )
}

fn outcome_text(outcome: &ToolOutcome) -> String {
    match outcome {
        ToolOutcome::Success { content } => content
            .iter()
            .filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        ToolOutcome::Error { code, message } => format!("{code}: {message}"),
        other => format!("{other:?}"),
    }
}

/// Runs Kit's calls and then Rowan's against a project holding `shared.txt` and, beside it,
/// `other/shared.txt`. With `hold_kit`, Kit's run stays open until Rowan's run finishes.
/// Returns Rowan's tool results in order.
async fn run_kit_then_rowan(kit: Vec<Call>, rowan: Vec<Call>, hold_kit: bool) -> Vec<String> {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    fs::write(project_root.join("shared.txt"), "alpha\n").unwrap();
    let other = root.path().join("other");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("shared.txt"), "alpha\n").unwrap();
    let rowan_calls: Vec<Call> = rowan
        .into_iter()
        .map(|(name, mut arguments)| {
            if arguments["path"] == "OTHER" {
                arguments["path"] = json!(other.join("shared.txt").to_string_lossy());
            }
            (name, arguments)
        })
        .collect();
    let kit_len = kit.len();
    let script: Vec<Option<Call>> = kit
        .into_iter()
        .map(Some)
        .chain([None])
        .chain(rowan_calls.into_iter().map(Some))
        .chain([None])
        .collect();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let mut provider =
        ScriptedProvider::new(Vec::new()).with_responder(move |call, _| {
            match script.get(call).cloned().flatten() {
                Some((name, arguments)) => tool_turn(&format!("call-{call}"), name, arguments),
                None => text_turn("done"),
            }
        });
    if hold_kit {
        provider = provider.with_gate_at_call(kit_len, started.clone(), release.clone());
    }
    let project = ProjectId::new();
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(provider),
        vec![
            ToolRegistration::project_file_read(project, project_root.clone()),
            ToolRegistration::project_edit(project, project_root.clone()),
            ToolRegistration::project_claim_file(project),
        ],
    );
    runtime
        .create_project(project, "fixture".into(), project_root.clone())
        .await
        .unwrap();
    let mut seats = Vec::new();
    for name in ["Kit", "Rowan"] {
        let (seat, task) = (SeatId::new(), TaskId::new());
        runtime
            .create_seat(project, seat, name.into(), "worker".into())
            .await
            .unwrap();
        runtime
            .create_task(project, task, "work".into(), seat)
            .await
            .unwrap();
        seats.push((seat, task, RunId::new()));
    }
    let generate = |(seat, task, run): (SeatId, TaskId, RunId)| {
        let runtime = runtime.clone();
        async move {
            generate_command(
                &runtime,
                CommandId::new(),
                run,
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                MessageId::new(),
                "go",
                Some(64),
            )
            .await
            .unwrap();
        }
    };
    let kit_run = tokio::spawn(generate(seats[0]));
    if hold_kit {
        started.notified().await;
        generate(seats[1]).await;
        release.notify_one();
        kit_run.await.unwrap();
    } else {
        kit_run.await.unwrap();
        generate(seats[1]).await;
    }
    let transcript = runtime.load_transcript_history(seats[1].2).await.unwrap();
    let results = transcript
        .iter()
        .flat_map(|message| message.content())
        .filter_map(|block| match block {
            ContentBlock::ToolResult(result) => Some(outcome_text(result.outcome())),
            _ => None,
        })
        .collect();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    results
}

#[tokio::test]
async fn a_claimed_file_shows_its_holder_to_readers_and_refuses_their_edits() {
    let results = run_kit_then_rowan(
        vec![claim("shared.txt")],
        vec![read("shared.txt"), edit("shared.txt")],
        true,
    )
    .await;
    assert!(results[0].contains("alpha") && results[0].contains("Kit is editing this file"));
    assert_eq!(results[1], "file_claimed: Kit is editing this file");
}

#[tokio::test]
async fn saving_releases_the_claim_and_the_next_read_names_who_saved() {
    let results = run_kit_then_rowan(
        vec![claim("shared.txt"), read("shared.txt"), edit("shared.txt")],
        vec![read("shared.txt"), edit("shared.txt")],
        true,
    )
    .await;
    assert!(results[0].contains("beta"));
    assert!(results[0].contains("Saved by Kit less than a minute ago"));
    assert!(!results[0].contains("is editing"));
    assert!(!results[1].contains("file_claimed"));
}

#[tokio::test]
async fn a_run_ending_releases_its_claims() {
    let results = run_kit_then_rowan(
        vec![claim("shared.txt")],
        vec![read("shared.txt"), edit("shared.txt")],
        false,
    )
    .await;
    assert!(!results[0].contains("is editing"));
    assert!(results[1].contains("edited shared.txt"));
}

#[tokio::test]
async fn the_same_relative_path_in_another_checkout_is_not_claimed() {
    let results = run_kit_then_rowan(
        vec![claim("shared.txt")],
        vec![read("OTHER"), edit("OTHER")],
        true,
    )
    .await;
    assert!(!results[0].contains("is editing"));
    assert!(results[1].contains("edited"));
}

#[tokio::test]
async fn queued_write_respects_a_claim_acquired_before_installation() {
    use futures_util::FutureExt as _;

    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let path = root.path().join("shared.txt");
    fs::write(&path, "original").unwrap();
    let target = crate::project_file_write::resolve_project_mutation_target(
        root.path(),
        "shared.txt",
        false,
    )
    .unwrap();
    let identity = target.identity.clone();
    let holder = SeatId::new();
    let cancellation = CancellationToken::new();
    let write = runtime.write_project_file(
        target,
        SeatId::new(),
        Some(ContentHash::sha256(b"original")),
        Some(&b"replacement"[..]),
        cancellation.clone(),
    );
    tokio::pin!(write);
    {
        let _mutation = runtime.inner.project_mutation_lock.lock().unwrap();
        // Queue the write before granting the claim, so checking only at tool entry fails.
        assert!(write.as_mut().now_or_never().is_none());
        assert_eq!(
            runtime.set_file_claim_if_active(
                &identity,
                (holder, RunId::new()),
                true,
                &cancellation
            ),
            Ok(Some(()))
        );
    }
    assert!(
        matches!(write.await, Err(crate::project_mutation::ProjectMutationWriteError::Claimed(seat)) if seat == holder)
    );
    assert_eq!(fs::read(path).unwrap(), b"original");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
