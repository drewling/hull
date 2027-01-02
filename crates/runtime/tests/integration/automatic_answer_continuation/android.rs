//! Private emulator fixture. Only the trusted test runner holds a client, never the APK.
//! Its child process pipes carry one question and answer, not a host endpoint.
use super::*;
use hull_runtime::{AnswerRejection, QuestionAccess};
use serde_json::json;

#[tokio::test]
#[ignore = "requires the Android study's one-shot instrumentation runner over stdio"]
async fn connected_answer_from_android() {
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn(
        "Continued after Android",
    )]));
    let h = Box::pin(harness_with_provider(provider)).await;
    let runtime = &h.runtime;
    let grant = || runtime.share_question(h.project, h.decision, QuestionAccess::Control);
    let client = grant();
    let question = client.read().await.unwrap();
    let [option] = question.options.as_slice() else {
        panic!("expected one response")
    };
    assert_eq!(question.state, DecisionState::Open);
    assert_eq!(option.response, DecisionResponseKind::ResolveBlock);
    assert!(option.constraints.is_empty());
    let blocker = question.blocker.unwrap();
    assert_eq!((blocker.task, blocker.owner), (h.task, h.seat));
    let snapshot = json!({
        "project": question.project, "decision": question.decision, "revision": question.revision.get(),
        "command": question.command, "option": option.id, "question": question.question,
        "requester": question.origin.requester, "task": question.origin.task, "blocker": blocker,
    });
    println!("ANDROID_QUESTION {snapshot}");
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
    let mut submission: serde_json::Value = serde_json::from_str(&line).unwrap();
    let answer = submission
        .as_object_mut()
        .unwrap()
        .remove("answer")
        .unwrap();
    assert_eq!(submission, snapshot);
    let text = answer.as_str().unwrap();
    assert!(!text.trim().is_empty());
    let payload = DecisionResponsePayload::ResolveBlock {
        answer: text.to_owned(),
    };
    let mut foreign = question.clone();
    foreign.project = ProjectId::new();
    assert_eq!(
        client
            .answer(&foreign, option.id, payload.clone())
            .await
            .unwrap_err()
            .answer_rejection(),
        Some(AnswerRejection::NotAuthorized)
    );
    assert_eq!(client.read().await.unwrap().state, DecisionState::Open);
    let competing = grant();
    let stale = competing.read().await.unwrap();
    let receipt = client
        .answer(&question, option.id, payload.clone())
        .await
        .unwrap();
    assert!(
        competing
            .answer(&stale, option.id, payload.clone())
            .await
            .is_err()
    );
    assert!(
        client
            .answer(
                &question,
                option.id,
                DecisionResponsePayload::ResolveBlock {
                    answer: format!("{text} changed")
                }
            )
            .await
            .is_err()
    );
    assert_eq!(
        client.answer(&question, option.id, payload).await.unwrap(),
        receipt
    );
    assert_eq!(client.read().await.unwrap().answer.as_ref(), Some(&receipt));
    assert_eq!(receipt.actor, Actor::User);
    assert_eq!(receipt.origin, AnswerOrigin::Manual);
    client.revoke().await;
    competing.revoke().await;
    let DecisionResponsePayload::ResolveBlock { answer } = receipt.payload else {
        panic!("expected blocked answer")
    };
    println!(
        "ANDROID_RECEIPT {}",
        json!({"decision":receipt.decision,"command":receipt.command,"option":receipt.selected_option,"answer":answer})
    );
    verify_continuation(&h, text).await;
}

async fn verify_continuation(h: &Harness, text: &str) {
    let runtime = &h.runtime;
    let scope = DecisionReadContext::for_local_user(vec![h.project]).unwrap();
    let history = runtime
        .decision_history_page(&scope, h.project, h.decision, None)
        .await
        .unwrap();
    assert_eq!(
        history
            .items
            .iter()
            .filter(|item| item.kind == hull_core::DecisionActivityKind::Answered)
            .count(),
        1
    );
    assert!(
        runtime
            .work_snapshot(h.project, h.task, 8)
            .await
            .unwrap()
            .blocked_reason
            .is_none()
    );
    crate::deliver_saved(h._root.path(), runtime).await;
    let run = runtime
        .latest_run_for_seat(Some(h.project), h.seat)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(run, h.decision_source_run);
    let record = runtime
        .run_record(Some(h.project), run)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.context.task(), Some(h.task));
    let transcript = runtime
        .transcript_page(Some(h.project), run, None, 100, 65536)
        .await
        .unwrap();
    assert!(transcript.blocks.iter().any(|block| {
        block
            .message
            .content()
            .iter()
            .any(|c| matches!(c,ContentBlock::Text{text} if text=="Continued after Android"))
    }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    h.provider.requests(|requests| {
        assert_eq!(requests.len(), 1);
        let matches = requests[0]
            .messages
            .iter()
            .filter(|message| {
                message.role() == Role::User
                    && message
                        .content()
                        .iter()
                        .any(|c| matches!(c,ContentBlock::Text{text:body} if body.contains(text)))
            })
            .count();
        assert_eq!(matches, 1);
    });
    println!(
        "ANDROID_VERIFIED task={} source={} continuation={run} answered=1 delivered=1 foreign=refused second=refused mutation=refused identical=same-receipt",
        h.task, h.decision_source_run
    );
}
