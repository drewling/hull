use super::take_read_hash;
use crate::{Runtime, ShutdownMode, Store, ToolRegistration};
use hull_core::{
    ContentBlock, ProjectId, RunContext, RunId, Scope, SeatId, TaskId, ToolCall, ToolCallId,
    ToolOutcome,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

fn read_call(arguments: Value) -> ToolCall {
    ToolCall::new(ToolCallId::new(), "project.read_file", arguments).unwrap()
}

fn page_json(outcome: ToolOutcome) -> Value {
    let ToolOutcome::Success { content } = outcome else {
        panic!("expected a successful page")
    };
    let ContentBlock::Text { text } = &content[0] else {
        panic!("expected page JSON")
    };
    serde_json::from_str(text).unwrap()
}

#[tokio::test]
async fn oversized_path_only_reads_authorize_the_next_edit_round() {
    let directory = tempfile::tempdir().unwrap();
    let contents = "read me\n".repeat((1024 * 1024 / 8) + 1);
    std::fs::write(directory.path().join("large.txt"), "small").unwrap();
    let project = ProjectId::new();
    let runtime = Runtime::new_with_tools(
        Store::open(directory.path().join("hull.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
        vec![ToolRegistration::project_file_read(
            project,
            directory.path(),
        )],
    )
    .unwrap();
    let seat = SeatId::new();
    let run = RunId::new();
    let context = RunContext::new(
        run,
        TaskId::new(),
        Scope::new(project, None, None).unwrap(),
        seat,
        vec![],
    );

    runtime
        .project_file_read(
            project,
            directory.path().into(),
            &context,
            1,
            &read_call(json!({"path":"large.txt"})),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    std::fs::write(directory.path().join("large.txt"), &contents).unwrap();

    let mut response = page_json(
        runtime
            .project_file_read(
                project,
                directory.path().into(),
                &context,
                1,
                &read_call(json!({"path":"large.txt"})),
                CancellationToken::new(),
            )
            .await
            .unwrap(),
    );
    assert_eq!(response["offset"], 0);
    assert_eq!(response["has_more"], true);
    assert_eq!(response["edit_receipt"], true);
    assert_eq!(
        response["consistency"],
        "observed_content_not_atomic_snapshot"
    );

    let mut reconstructed = String::new();
    loop {
        assert_eq!(response["offset"], reconstructed.len() as u64);
        reconstructed.push_str(response["text"].as_str().unwrap());
        assert_eq!(response["end_offset"], reconstructed.len() as u64);
        assert_eq!(response["edit_receipt"], true);
        if !response["has_more"].as_bool().unwrap() {
            break;
        }
        let call = read_call(json!({
            "path": "large.txt",
            "offset": response["next_offset"],
            "version": response["version"],
        }));
        response = page_json(
            runtime
                .project_file_read(
                    project,
                    directory.path().into(),
                    &context,
                    1,
                    &call,
                    CancellationToken::new(),
                )
                .await
                .unwrap(),
        );
    }
    assert_eq!(reconstructed, contents);
    assert_eq!(
        take_read_hash(&runtime, project, seat, run, 2, "large.txt"),
        Some(
            hull_core::ContentHash::new(response["version"].as_str().unwrap().to_owned()).unwrap()
        )
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
