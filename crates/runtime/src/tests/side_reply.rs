use super::messaging::{BusySeat, ask_and_finish, set_up_busy_seat};
use super::*;
use tokio::sync::{Semaphore, mpsc, oneshot};

/// Turn requests wait for the test to answer; quick replies wait for their gate.
// Bespoke: holds a turn and a reply beside it open at once.
struct BesideProvider {
    turns: mpsc::UnboundedSender<(Vec<Message>, oneshot::Sender<Turn>)>,
    replies: mpsc::UnboundedSender<String>,
    reply_gate: Arc<Semaphore>,
}

impl Provider for BesideProvider {
    fn stream(
        &self,
        request: hull_providers::ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<hull_providers::ProviderStream, ProviderError>> {
        Box::pin(async move {
            let turn = if request
                .cache_key()
                .is_some_and(|key| key.ends_with("-reply"))
            {
                assert!(request.tools().is_empty(), "a quick reply cannot act");
                self.replies.send(said(request.messages())).unwrap();
                tokio::select! {
                    () = cancellation.cancelled() => return Err(ProviderError::Cancelled),
                    permit = self.reply_gate.acquire() => permit.unwrap().forget(),
                }
                text_turn("I will add the date at my next step.")
            } else {
                let (answer, turn) = oneshot::channel();
                self.turns
                    .send((request.messages().to_vec(), answer))
                    .unwrap();
                turn.await.unwrap()
            };
            Ok(Box::pin(stream::iter(turn)) as hull_providers::ProviderStream)
        })
    }
}

pub(super) fn said(messages: &[Message]) -> String {
    messages
        .iter()
        .flat_map(|message| message.content())
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

async fn idle(runtime: &Runtime) {
    while !runtime.working_seats().is_empty() {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn a_message_to_a_working_seat_is_answered_beside_the_turn_and_still_reaches_it() {
    let root = tempfile::tempdir().unwrap();
    let (turns, mut requests) = mpsc::unbounded_channel();
    let (replies, mut reply_requests) = mpsc::unbounded_channel();
    let reply_gate = Arc::new(Semaphore::new(0));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(BesideProvider {
            turns,
            replies,
            reply_gate: reply_gate.clone(),
        }),
    );
    let seat = runtime.hull_seat_id();
    let send = |text: &str| {
        let runtime = runtime.clone();
        let input = DeliverSeatMessageInput {
            seat,
            message: Message::from_text(Role::User, text.to_owned()),
            execution: SeatMessageExecution {
                run: RunId::new(),
                work: None,
                route: RouteId::from("scripted-route"),
                max_output_tokens: None,
            },
            steer_busy: true,
        };
        async move {
            let run = input.execution.run;
            let handle = runtime.send_to_seat(input).await.unwrap();
            (run, handle)
        }
    };
    let read_todo = || tool_turn("call", "todo", serde_json::json!({"action": "read"}));

    // Answered while the turn's request is still open. The reply is saved under the message, and
    // the turn reads both, then gives its own answer.
    let (run, first) = send("write the report").await;
    let (_, turn) = requests.recv().await.unwrap();
    let (_, question) = send("put the date on it").await;
    let asked = reply_requests.recv().await.unwrap();
    assert!(
        asked.contains("write the report")
            && asked.contains("The new message:\nput the date on it"),
        "{asked}"
    );
    reply_gate.add_permits(1);
    assert!(matches!(
        question.admitted.await.unwrap(),
        Err(RuntimeError::RunSteered)
    ));
    let saved = runtime.load_transcript_history(run).await.unwrap();
    assert!(saved.last().is_some_and(Message::is_side_reply));
    // Unread at once, while the turn still works.
    let unread = runtime.unread_chats().await.unwrap();
    assert!(matches!(unread[..], [chat] if chat.seat == seat && !chat.done));
    assert!(turn.send(read_todo()).is_ok());
    let (request, turn) = requests.recv().await.unwrap();
    let request = said(&request);
    assert!(
        request.contains("put the date on it")
            && request.contains("I will add the date")
            && request.contains("you already sent the reply above"),
        "{request}"
    );
    assert!(turn.send(text_turn("report, dated")).is_ok());
    first.wait_for_completion().await.unwrap();

    // The turn writes its final answer while the reply is still being written: the answer goes
    // out, and the next turn reads the message as usual.
    let (_, second) = send("write another").await;
    let (_, turn) = requests.recv().await.unwrap();
    let (_, question) = send("date that one too").await;
    reply_requests.recv().await.unwrap();
    assert!(turn.send(text_turn("report")).is_ok());
    second.wait_for_completion().await.unwrap();
    let (request, turn) = requests.recv().await.unwrap();
    assert!(said(&request).contains("date that one too"));
    assert!(turn.send(text_turn("report, dated")).is_ok());
    question.wait_for_completion().await.unwrap();

    // A turn that ends without reading the answered message is followed by one that acts on it.
    let (_, ending) = send("write one more").await;
    let (_, turn) = requests.recv().await.unwrap();
    let (_, question) = send("put the date on that").await;
    reply_requests.recv().await.unwrap();
    reply_gate.add_permits(1);
    assert!(matches!(
        question.admitted.await.unwrap(),
        Err(RuntimeError::RunSteered)
    ));
    assert!(turn.send(vec![Err(ProviderError::InvalidRequest)]).is_ok());
    assert!(ending.wait_for_completion().await.is_err());
    let (request, turn) = requests.recv().await.unwrap();
    // Hull's own nudge starts that turn and stays out of the chat.
    assert!(request.iter().any(crate::is_side_reply_follow_up));
    let request = said(&request);
    assert!(
        request.contains("put the date on that")
            && request.contains("you already sent the reply above"),
        "{request}"
    );
    assert!(turn.send(text_turn("dated")).is_ok());
    idle(&runtime).await;
    // A final answer written while the reply lands may already have done what was asked. The
    // follow-up that finds nothing left saves no reply of its own.
    let (_, satisfied) = send("write the summary").await;
    let (_, turn) = requests.recv().await.unwrap();
    let (_, question) = send("stop looking and report now").await;
    reply_requests.recv().await.unwrap();
    reply_gate.add_permits(1);
    assert!(matches!(
        question.admitted.await.unwrap(),
        Err(RuntimeError::RunSteered)
    ));
    assert!(turn.send(text_turn("summary")).is_ok());
    satisfied.wait_for_completion().await.unwrap();
    let (request, turn) = requests.recv().await.unwrap();
    assert!(request.iter().any(crate::is_side_reply_follow_up));
    runtime.mark_chat_seen(seat).await.unwrap();
    assert!(turn.send(text_turn("")).is_ok());
    idle(&runtime).await;
    // Nothing new to read, so a chat already seen stays read.
    assert!(runtime.unread_chats().await.unwrap().is_empty());
    // Newest first.
    let runs = runtime.seat_transcript_runs(None, seat).await.unwrap();
    let follow_up = runtime
        .load_transcript_history(runs.first().unwrap().run)
        .await
        .unwrap();
    assert!(follow_up.iter().any(crate::is_side_reply_follow_up));
    assert!(
        follow_up
            .iter()
            .all(|message| message.role() != Role::Assistant),
        "{follow_up:?}"
    );
    // Clearing the chat also drops what was not read.
    runtime.side_replies().insert(
        (None, seat),
        crate::side_reply::UnreadReplies {
            execution: SeatMessageExecution {
                run: RunId::new(),
                work: None,
                route: RouteId::from("scripted-route"),
                max_output_tokens: None,
            },
            messages: Vec::new(),
        },
    );
    runtime.clear_transcript_context(None, seat).await.unwrap();
    assert!(!runtime.has_side_reply((None, seat)));

    // Stop ends the reply too, and leaves nothing to read later.
    let (run, third) = send("write a third").await;
    let (_, _turn) = requests.recv().await.unwrap();
    let (_, _question) = send("how far are you?").await;
    reply_requests.recv().await.unwrap();
    runtime.cancel_seat_message(run).await.unwrap();
    assert!(third.wait_for_completion().await.is_err());
    // The stopped turn's waiting message gets its own turn, as it always has.
    let (request, turn) = requests.recv().await.unwrap();
    assert!(said(&request).contains("how far are you?"));
    assert!(turn.send(text_turn("stopped")).is_ok());

    // A turn that fails while a reply is still being written cancels it, so quitting does not
    // wait for it.
    idle(&runtime).await;
    let (_, fourth) = send("write a fourth").await;
    let (_, turn) = requests.recv().await.unwrap();
    let (_, _question) = send("still there?").await;
    reply_requests.recv().await.unwrap();
    assert!(turn.send(vec![Err(ProviderError::InvalidRequest)]).is_ok());
    assert!(fourth.wait_for_completion().await.is_err());
    let (_, turn) = requests.recv().await.unwrap();
    assert!(turn.send(text_turn("here")).is_ok());
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        runtime.shutdown(ShutdownMode::Drain),
    )
    .await
    .expect("a quick reply stalled shutdown")
    .unwrap();
    assert!(runtime.inner.side_replies.lock().unwrap().is_empty());
}

/// The turn ends waiting on a teammate, so its follow-up has nothing to add and owes no answer.
#[tokio::test]
async fn a_silent_follow_up_leaves_work_waiting_on_a_teammate() {
    let root = tempfile::tempdir().unwrap();
    let (turns, mut requests) = mpsc::unbounded_channel();
    let (replies, mut reply_requests) = mpsc::unbounded_channel();
    let reply_gate = Arc::new(Semaphore::new(0));
    let ids = BusySeat {
        project: ProjectId::new(),
        alpha: SeatId::new(),
        bravo: SeatId::new(),
        task: TaskId::new(),
    };
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(BesideProvider {
            turns,
            replies,
            reply_gate: reply_gate.clone(),
        }),
        vec![ToolRegistration::project_send_message(ids.project)],
    );
    set_up_busy_seat(&runtime, root.path(), ids).await;
    runtime
        .create_seat(
            ids.project,
            SeatId::new(),
            "Charlie".into(),
            "worker".into(),
        )
        .await
        .unwrap();
    let request = ask_and_finish(
        &runtime,
        ids,
        ids.alpha,
        "count the beds",
        RunState::Completed,
    )
    .await;
    let (_, turn) = requests.recv().await.unwrap();
    let question = runtime
        .send_to_seat(DeliverSeatMessageInput {
            seat: ids.bravo,
            message: Message::from_text(Role::User, "and the chairs"),
            execution: SeatMessageExecution {
                run: RunId::new(),
                work: Some((Scope::of_project(ids.project), request)),
                route: RouteId::from("scripted-route"),
                max_output_tokens: None,
            },
            steer_busy: true,
        })
        .await
        .unwrap();
    reply_requests.recv().await.unwrap();
    reply_gate.add_permits(1);
    assert!(matches!(
        question.admitted.await.unwrap(),
        Err(RuntimeError::RunSteered)
    ));
    let pass_on = serde_json::json!({"to": "Charlie", "text": "count the trees", "wait_for_reply": true, "on_behalf_of": "Alpha"});
    // The user's message joined this turn, so the call names the request it serves.
    assert!(
        turn.send(tool_turn("pass", "send_message", pass_on))
            .is_ok()
    );
    // Charlie's turn stays open. The other request is the follow-up.
    let (mut follow_up, mut helper) = (None, None);
    while follow_up.is_none() || helper.is_none() {
        let (messages, answer) = requests.recv().await.unwrap();
        if messages.iter().any(crate::is_side_reply_follow_up) {
            follow_up = Some(answer);
        } else {
            helper = Some(answer);
        }
    }
    let follow_up = follow_up.unwrap();
    assert!(follow_up.send(text_turn("")).is_ok());
    let bravo = (Some(ids.project), ids.bravo);
    // Idle, without another call demanding a reply.
    let asked_again = tokio::select! {
        request = requests.recv() => request.map(|(messages, _)| said(&messages)),
        () = async {
            while runtime.working_seats().contains(&bravo) {
                tokio::task::yield_now().await;
            }
        } => None,
    };
    assert_eq!(asked_again, None);
    let runs = runtime
        .seat_transcript_runs(Some(ids.project), ids.bravo)
        .await
        .unwrap();
    let record = runtime
        .run_record(Some(ids.project), runs.first().unwrap().run)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.state, RunState::Completed);
    let work = runtime
        .work_snapshot(ids.project, request, 1)
        .await
        .unwrap();
    assert_eq!(work.state, hull_core::TaskState::Pending);
    drop(helper);
    runtime.shutdown(ShutdownMode::CancelActive).await.unwrap();
}
