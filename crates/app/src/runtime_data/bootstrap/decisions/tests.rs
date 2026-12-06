use super::super::tests::block_on_without_tokio;
use super::*;

#[test]
fn routed_question_answer_uses_public_runtime_and_sqlite() {
    let (_root, runtime, executor, data) =
        super::super::test_support::routed_question_runtime_fixture();
    let project = data.project();
    let answer = super::super::test_support::ask_routed_question(&data);
    let other = super::super::test_support::ask_routed_question(&data);
    let inbox = block_on_without_tokio(data.load_inbox(
        CommandId::new(),
        vec![project],
        DecisionInboxFilter::WaitingOnYou,
        None,
    ))
    .result
    .unwrap();
    assert_eq!(inbox.decisions.len(), 2);
    assert!(
        inbox
            .decisions
            .iter()
            .any(|item| item.request.id == answer.answer.decision)
    );
    assert!(
        inbox
            .decisions
            .iter()
            .any(|item| item.request.id == other.answer.decision)
    );
    assert_eq!(
        block_on_without_tokio(data.load_inbox_count(vec![project])).unwrap(),
        2
    );
    block_on_without_tokio(data.answer_decision(answer.clone())).unwrap();
    let profile = executor.block_on(runtime.user_profile()).unwrap();
    assert_eq!(profile.evidence.len(), 1);
    assert!(profile.evidence[0].text.contains("Keep"));
    for (filter, expected) in [
        (DecisionInboxFilter::WaitingOnYou, other.answer.decision),
        (DecisionInboxFilter::Answered, answer.answer.decision),
    ] {
        let page =
            block_on_without_tokio(data.load_inbox(CommandId::new(), vec![project], filter, None))
                .result
                .unwrap();
        assert_eq!(page.decisions.len(), 1);
        assert_eq!(page.decisions[0].request.id, expected);
    }
    assert_eq!(
        block_on_without_tokio(data.load_inbox_count(vec![project])).unwrap(),
        1
    );
    assert_ne!(
        block_on_without_tokio(data.load_decision_history(
            vec![project],
            project,
            answer.answer.decision,
            None
        ))
        .unwrap()
        .items
        .len(),
        0
    );
    drop(data);
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}
