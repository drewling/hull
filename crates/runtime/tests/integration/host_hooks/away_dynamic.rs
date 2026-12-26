use super::*;
use hull_core::{Actor, DecisionId};
use hull_runtime::DecisionReadContext;
use serde_json::json;

async fn ask_while_away(runtime: &hull_runtime::Runtime) -> DecisionId {
    let source = RunId::new();
    crate::tell_seat(runtime, runtime.hull_seat_id(), source, "Choose").await;
    let transcript = runtime
        .transcript_page(None, source, None, 100, 65536)
        .await
        .unwrap();
    transcript
        .blocks
        .iter()
        .flat_map(|row| row.message.content())
        .find_map(|block| match block {
            ContentBlock::ToolCall(call) if call.name() == "project.ask_user" => {
                Some(DecisionId::from_uuid(call.id().as_uuid()))
            }
            _ => None,
        })
        .unwrap()
}

#[tokio::test]
async fn failed_post_tool_hook_keeps_away_question_manually_answerable() {
    let root = tempfile::tempdir().unwrap();
    let server = super::away_transform::serve_tool(
        root.path(),
        json!({"question":"Which direction?","options":["North","South"]}),
        "project__ask_user",
        1,
    );
    std::fs::write(
        root.path().join("hooks.json"),
        serde_json::to_vec(&json!({
            "hooks": {"PostToolUse": [{"matcher":"project.*", "hooks":[{"type":"command", "command":"exit 9"}]}]}
        }))
        .unwrap(),
    )
    .unwrap();
    let runtime = open_project_free_host_runtime(root.path(), environment(root.path()).await)
        .await
        .unwrap()
        .runtime;
    crate::set_away(&runtime, Actor::User).await;
    let decision = ask_while_away(&runtime).await;
    let read = DecisionReadContext::for_local_user_including_host(Vec::new());
    let record = runtime
        .get_decision(&read, None, decision)
        .await
        .unwrap()
        .unwrap();
    assert!(record.answer.is_none());
    assert!(record.snapshot.away_triage.is_none());
    assert_eq!(
        record.snapshot.request.state,
        hull_core::DecisionState::Open
    );
    let run = runtime
        .latest_run_for_seat(None, runtime.hull_seat_id())
        .await
        .unwrap()
        .unwrap();
    let transcript = runtime
        .transcript_page(None, run, None, 100, 65536)
        .await
        .unwrap();
    assert!(transcript.blocks.iter().any(|row| {
        row.message.content().iter().any(|block| matches!(block,
        ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Success { .. })
    ))
    }));
    assert!(
        transcript
            .blocks
            .iter()
            .any(|row| row.message.role() == Role::HookNote)
    );
    let option = &record.snapshot.request.response_options[0];
    runtime
        .answer_decision(hull_runtime::AnswerDecisionInput {
            answer: hull_core::DecisionAnswer {
                decision,
                command: hull_core::CommandId::new(),
                actor: Actor::User,
                origin: hull_core::AnswerOrigin::Manual,
                selected_option: option.id,
                payload: hull_core::DecisionResponsePayload::Choose {
                    value: hull_core::DecisionValue::Text(option.label.clone()),
                },
                proposal: None,
                note: None,
            },
            owner: None,
            continuation_wake: Some(hull_core::WakeId::new()),
        })
        .await
        .unwrap();
    assert!(
        runtime
            .get_decision(&read, None, decision)
            .await
            .unwrap()
            .unwrap()
            .answer
            .is_some()
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    server.join().unwrap();
}
