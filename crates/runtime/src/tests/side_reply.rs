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

fn said(messages: &[Message]) -> String {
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
            let handle = runtime
                .send_to_seat_with_cancellation(input, CancellationToken::new())
                .await
                .unwrap();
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

    // The turn writes its final answer while the reply is still being written: it waits, then
    // does what was asked rather than ending on the promise.
    let (_, second) = send("write another").await;
    let (_, turn) = requests.recv().await.unwrap();
    let (_, _question) = send("date that one too").await;
    reply_requests.recv().await.unwrap();
    assert!(turn.send(text_turn("report")).is_ok());
    reply_gate.add_permits(1);
    let (request, turn) = requests.recv().await.unwrap();
    let request = said(&request);
    assert!(
        request.contains("date that one too") && request.contains("has not been shown"),
        "{request}"
    );
    assert!(turn.send(text_turn("report, dated")).is_ok());
    second.wait_for_completion().await.unwrap();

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
