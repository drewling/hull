use super::*;
use hull_core::{Scope, TaskId};
use tokio::sync::Notify;

fn user(text: &str) -> Message {
    Message::from_text(Role::User, text)
}

fn echo_provider() -> Arc<ScriptedProvider> {
    Arc::new(
        ScriptedProvider::new(vec![text_turn("unused")])
            .with_responder(|call, _| text_turn(&format!("reply {call}"))),
    )
}

/// Sends `message` to the Hull lead, or to the project seat's task, and waits for its reply.
async fn send(
    runtime: &Runtime,
    seat: SeatId,
    work: Option<(ProjectId, TaskId)>,
    message: &Message,
) {
    runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                steer_busy: false,
                seat,
                message: message.clone(),
                execution: SeatMessageExecution {
                    run: RunId::new(),
                    work: work.map(|(project, task)| (Scope::of_project(project), task)),
                    route: RouteId::from("rewind"),
                    max_output_tokens: None,
                },
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
}

/// What the model was shown on its latest turn: user and assistant text only.
fn last_conversation(provider: &ScriptedProvider) -> Vec<String> {
    provider.requests(|requests| {
        requests
            .last()
            .unwrap()
            .messages
            .iter()
            .filter(|message| matches!(message.role(), Role::User | Role::Assistant))
            .filter(|message| !hull_runtime::is_default_seat_system_message(message))
            .flat_map(|message| message.content())
            .filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.clone()),
                _ => None,
            })
            .collect()
    })
}

#[tokio::test]
async fn rewinding_the_hull_chat_corrects_the_next_turn_also_after_restart() {
    let root = tempfile::tempdir().unwrap();
    let provider = echo_provider();
    let runtime = host_question_runtime(root.path(), provider.clone(), "rewind").await;
    let seat = runtime.hull_seat_id();
    let wrong = user("second, with a mistake");
    send(&runtime, seat, None, &user("first")).await;
    send(&runtime, seat, None, &wrong).await;

    let returned = runtime.rewind_chat(None, seat, wrong.id()).await.unwrap();
    assert_eq!(returned, Some(wrong.clone()));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let runtime = host_question_runtime(root.path(), provider.clone(), "rewind").await;
    send(&runtime, seat, None, &user("second, corrected")).await;
    assert_eq!(
        last_conversation(&provider),
        ["first", "reply 0", "second, corrected"]
    );

    // An agent reply stays, and the chat ends there.
    let kept = runtime
        .seat_transcript_runs(None, seat)
        .await
        .unwrap()
        .into_iter()
        .next_back()
        .unwrap();
    let reply = runtime
        .transcript_page(None, kept.run, None, 100, 65536)
        .await
        .unwrap()
        .blocks
        .into_iter()
        .find(|block| block.message.role() == Role::Assistant)
        .unwrap()
        .message;
    assert_eq!(
        runtime.rewind_chat(None, seat, reply.id()).await.unwrap(),
        None
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let runtime = host_question_runtime(root.path(), provider.clone(), "rewind").await;
    send(&runtime, seat, None, &user("third")).await;
    assert_eq!(last_conversation(&provider), ["first", "reply 0", "third"]);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn rewinding_a_seat_chat_leaves_other_seats_alone_and_waits_for_its_run() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("unused")])
            .with_responder(|call, _| text_turn(&format!("reply {call}")))
            .with_gate_at_call(4, started.clone(), release.clone()),
    );
    let runtime = host_question_runtime(root.path(), provider.clone(), "rewind").await;
    let project = ProjectId::new();
    runtime
        .create_project(project, "Rewind".into(), root.path().to_path_buf())
        .await
        .unwrap();
    let (first, second) = (SeatId::new(), SeatId::new());
    let tasks = [TaskId::new(), TaskId::new()];
    let request = user("request");
    for (seat, task) in [first, second].into_iter().zip(tasks) {
        runtime
            .create_seat(project, seat, "Seat".into(), "assistant".into())
            .await
            .unwrap();
        runtime
            .create_task_with_input(project, task, "Chat".into(), seat, vec![request.clone()])
            .await
            .unwrap();
        send(&runtime, seat, Some((project, task)), &request).await;
    }
    let wrong = user("follow-up with a mistake");
    send(&runtime, first, Some((project, tasks[0])), &wrong).await;
    send(
        &runtime,
        second,
        Some((project, tasks[1])),
        &user("other follow-up"),
    )
    .await;

    let active = {
        let runtime = runtime.clone();
        let message = user("slow");
        tokio::spawn(
            async move { send(&runtime, first, Some((project, tasks[0])), &message).await },
        )
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    assert!(matches!(
        runtime.rewind_chat(Some(project), first, wrong.id()).await,
        Err(hull_runtime::RuntimeError::RewindWhileRunActive)
    ));
    release.notify_one();
    active.await.unwrap();

    // The restored message is the one sent, now with the folder its links resolve against.
    let restored = runtime
        .rewind_chat(Some(project), first, wrong.id())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (restored.id(), restored.content()),
        (wrong.id(), wrong.content())
    );
    assert!(restored.path_context().is_some());
    send(
        &runtime,
        first,
        Some((project, tasks[0])),
        &user("corrected"),
    )
    .await;
    assert_eq!(
        last_conversation(&provider),
        ["request", "reply 0", "corrected"],
        "the rewound message and everything after it are gone"
    );
    send(&runtime, second, Some((project, tasks[1])), &user("again")).await;
    let other = last_conversation(&provider);
    assert_eq!(other.first().map(String::as_str), Some("request"));
    assert!(other.iter().any(|text| text == "other follow-up"));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
