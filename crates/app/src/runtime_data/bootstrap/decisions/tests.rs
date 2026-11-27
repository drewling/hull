use super::super::tests::block_on_without_tokio;
use super::super::{MAX_ACTIVE_READS, ReadAdmission};
use super::*;

#[test]
fn answer_errors_only_release_command_on_definitive_rejection() {
    use super::super::test_support::{ask_routed_question, routed_question_runtime_fixture};
    use hull_core::{DecisionId, DecisionOptionId};
    use hull_runtime::RuntimeError;

    let (_root, runtime, executor, data) = routed_question_runtime_fixture();
    let answer = ask_routed_question(&data);
    let mut unavailable = answer.clone();
    unavailable.answer.decision = DecisionId::new();
    assert!(matches!(
        executor.block_on(data.answer_decision(unavailable)),
        Err(AnswerSubmissionError::Rejected(
            AnswerRejection::QuestionUnavailable
        ))
    ));

    let mut invalid = answer;
    invalid.answer.selected_option = DecisionOptionId::new();
    assert!(matches!(
        executor.block_on(data.answer_decision(invalid)),
        Err(AnswerSubmissionError::Rejected(
            AnswerRejection::InvalidAnswer
        ))
    ));

    for error in [RuntimeError::ShuttingDown, RuntimeError::StoreWorkerFailed] {
        assert!(matches!(
            AnswerSubmissionError::from(error),
            AnswerSubmissionError::RetrySameCommand(ProjectLoadError::Runtime(_))
        ));
    }
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[test]
fn routed_question_answer_uses_public_runtime_and_sqlite() {
    let (_root, runtime, executor, data) =
        super::super::test_support::routed_question_runtime_fixture();
    let project = data.project();
    let answer = super::super::test_support::ask_routed_question(&data);
    let inbox = block_on_without_tokio(data.load_inbox(
        CommandId::new(),
        vec![project],
        DecisionInboxFilter::WaitingOnYou,
        None,
    ))
    .result
    .unwrap();
    assert_eq!(inbox.decisions.len(), 1);
    assert_eq!(inbox.decisions[0].request.id, answer.answer.decision);
    assert_eq!(
        block_on_without_tokio(data.load_inbox_count(vec![project])).unwrap(),
        1
    );
    block_on_without_tokio(data.answer_decision(answer.clone())).unwrap();
    let profile = executor.block_on(runtime.user_profile()).unwrap();
    assert_eq!(profile.evidence.len(), 1);
    assert!(profile.evidence[0].text.contains("Keep"));
    assert_eq!(
        block_on_without_tokio(data.load_inbox(
            CommandId::new(),
            vec![project],
            DecisionInboxFilter::WaitingOnYou,
            None
        ))
        .result
        .unwrap()
        .decisions
        .len(),
        0
    );
    assert_eq!(
        block_on_without_tokio(data.load_inbox(
            CommandId::new(),
            vec![project],
            DecisionInboxFilter::Answered,
            None
        ))
        .result
        .unwrap()
        .decisions
        .len(),
        1
    );
    assert_eq!(
        block_on_without_tokio(data.load_inbox_count(vec![project])).unwrap(),
        0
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

#[test]
fn inbox_count_tracks_questions_still_waiting_on_the_user() {
    let (_root, runtime, executor, data) =
        super::super::test_support::routed_question_runtime_fixture();
    let project = data.project();
    let answered = super::super::test_support::ask_routed_question(&data);
    super::super::test_support::ask_routed_question(&data);

    assert_eq!(
        block_on_without_tokio(data.load_inbox_count(vec![project])).unwrap(),
        2
    );
    block_on_without_tokio(data.answer_decision(answered)).unwrap();
    assert_eq!(
        block_on_without_tokio(data.load_inbox_count(vec![project])).unwrap(),
        1
    );

    drop(data);
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[test]
fn real_sqlite_bridge_runs_without_tokio_on_ui_thread() {
    let root = std::env::temp_dir().join(format!("hull-decisions-{}", uuid::Uuid::now_v7()));
    let mut host = crate::runtime_data::test_support::start_test_host(root.clone()).unwrap();
    let data = super::super::test_support::create_host_project(&host);
    let projects = vec![data.project()];
    let request = CommandId::new();
    let outcome = block_on_without_tokio(data.load_inbox(
        request,
        projects.clone(),
        DecisionInboxFilter::WaitingOnYou,
        None,
    ));
    assert_eq!(outcome.request, request);
    assert_eq!(outcome.result.unwrap().decisions.len(), 0);
    assert_eq!(
        block_on_without_tokio(data.load_inbox_count(projects.clone()),).unwrap(),
        0
    );
    let invalid = block_on_without_tokio(data.load_inbox(
        request,
        vec![],
        DecisionInboxFilter::WaitingOnYou,
        None,
    ));
    assert_eq!(invalid.result.unwrap().decisions, Vec::default());
    assert_eq!(
        block_on_without_tokio(data.load_decision_history(
            projects.clone(),
            data.project(),
            DecisionId::new(),
            None
        ))
        .unwrap()
        .items
        .len(),
        0
    );
    let (_, input) = crate::decisions::test_support::fixture();
    assert!(matches!(
        block_on_without_tokio(data.answer_decision(input.clone())),
        Err(AnswerSubmissionError::Rejected(
            AnswerRejection::QuestionUnavailable
        ))
    ));
    let guards: Vec<_> = (0..MAX_ACTIVE_READS)
        .map(|_| match data.tracker.begin() {
            ReadAdmission::Acquired(g) => g,
            _ => panic!("slot should be free"),
        })
        .collect();
    assert!(matches!(
        block_on_without_tokio(data.answer_decision(input.clone())),
        Err(AnswerSubmissionError::RetrySameCommand(
            ProjectLoadError::Busy
        ))
    ));
    drop(guards);
    host.shutdown_and_join();
    let stopped = block_on_without_tokio(data.load_inbox(
        request,
        projects,
        DecisionInboxFilter::WaitingOnYou,
        None,
    ));
    assert!(matches!(
        stopped.result,
        Err(ProjectLoadError::ExecutorStopped)
    ));
    assert!(matches!(
        block_on_without_tokio(data.answer_decision(input)),
        Err(AnswerSubmissionError::RetrySameCommand(
            ProjectLoadError::ExecutorStopped
        ))
    ));
    drop(data);
    drop(host);
    std::fs::remove_dir_all(root).unwrap();
}
