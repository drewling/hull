use super::*;
use hull_core::{ProjectId, RunId, SeatId, TaskId};
use tokio::sync::{Notify, Semaphore, mpsc, oneshot};

/// The test answers each model request: a context reading asks for another tool call at that
/// size, `None` ends the turn. Summary requests wait for the gate.
// Bespoke: holds a summary open while the test drives the turns beside it.
struct GatedSummaryProvider {
    turns: mpsc::UnboundedSender<(Vec<Message>, oneshot::Sender<Option<u64>>)>,
    calls: AtomicUsize,
    summary_started: Arc<Notify>,
    summary_gate: Arc<Semaphore>,
    summary_cancelled: Arc<Notify>,
}

struct Abandoned(Option<Arc<Notify>>);

impl Abandoned {
    fn disarm(mut self) {
        self.0 = None;
    }
}

impl Drop for Abandoned {
    fn drop(&mut self) {
        if let Some(abandoned) = &self.0 {
            abandoned.notify_one();
        }
    }
}

impl Provider for GatedSummaryProvider {
    fn stream(
        &self,
        request: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        Box::pin(async move {
            if request.tools().is_empty() {
                self.summary_started.notify_one();
                // Runtime drops a cancelled request's future.
                let unfinished = Abandoned(Some(self.summary_cancelled.clone()));
                self.summary_gate.acquire().await.unwrap().forget();
                unfinished.disarm();
                return Ok(Box::pin(stream::iter([
                    Ok(ProviderEvent::TextDelta("Objective: done so far.".into())),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream);
            }
            let (reply, answer) = oneshot::channel();
            self.turns
                .send((request.messages().to_vec(), reply))
                .unwrap();
            let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            let context = tokio::select! {
                () = cancellation.cancelled() => return Err(ProviderError::Cancelled),
                context = answer => context.unwrap(),
            };
            let Some(context) = context else {
                return Ok(Box::pin(stream::iter([
                    Ok(ProviderEvent::TextDelta("answer".into())),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream);
            };
            let tools = CountingCompactionProvider::tool_call_stream(
                &format!("call-{call}"),
                "todo",
                serde_json::json!({"action": "read"}),
            );
            let usage = stream::iter([Ok(ProviderEvent::Usage(TokenUsage {
                input: context,
                context_total: Some(context),
                ..Default::default()
            }))]);
            Ok(Box::pin(futures_util::StreamExt::chain(usage, tools)) as ProviderStream)
        })
    }
}

fn called(request: &[Message]) -> Vec<&str> {
    request
        .iter()
        .flat_map(Message::content)
        .filter_map(|block| match block {
            ContentBlock::ToolCall(call) => call.provider_call_id().map(ProviderCallId::as_str),
            _ => None,
        })
        .collect()
}

fn summarized(request: &[Message]) -> bool {
    request
        .iter()
        .any(|message| message.covered_up_to().is_some())
}

async fn summary_written(runtime: &Runtime, project: ProjectId, seat: SeatId) {
    while !runtime
        .inner
        .pending_summaries
        .lock()
        .unwrap()
        .get(&(Some(project), seat))
        .is_some_and(|pending| pending.task.is_finished())
    {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn summary_is_written_beside_the_work_and_swapped_in_at_a_step_boundary() {
    let root = tempfile::tempdir().unwrap();
    let (turns, mut requests) = mpsc::unbounded_channel();
    let (started, gate, cancelled) = (
        Arc::new(Notify::new()),
        Arc::new(Semaphore::new(0)),
        Arc::new(Notify::new()),
    );
    let (mut route, registration) = test_route_and_provider(Arc::new(GatedSummaryProvider {
        turns,
        calls: AtomicUsize::new(0),
        summary_started: started.clone(),
        summary_gate: gate.clone(),
        summary_cancelled: cancelled.clone(),
    }));
    // A 1,050,000-token window: summaries start ahead at 803,250 and are needed at 945,000.
    route.model = "gpt-6-luna".into();
    let runtime = Runtime::new(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![route],
        vec![registration],
    )
    .unwrap();
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    create_project_and_task(&runtime, project, seat, task).await;
    let run = |run| {
        let runtime = runtime.clone();
        tokio::spawn(async move {
            generate_with_compaction_fixture_for_run(&runtime, project, seat, task, run).await
        })
    };
    macro_rules! next {
        () => {
            requests.recv().await.unwrap()
        };
    }

    // The seat keeps working while the summary is written, then continues from it.
    let generation = run(RunId::new());
    let (_, reply) = next!();
    reply.send(Some(850_000)).unwrap();
    let (request, reply) = next!();
    started.notified().await;
    assert!(!summarized(&request));
    reply.send(Some(860_000)).unwrap();
    let (request, reply) = next!();
    assert!(!summarized(&request));
    assert_eq!(called(&request), ["call-1", "call-2"]);
    gate.add_permits(1);
    summary_written(&runtime, project, seat).await;
    reply.send(Some(870_000)).unwrap();
    let (request, reply) = next!();
    assert!(summarized(&request));
    assert_eq!(called(&request), ["call-2", "call-3"], "newer work is kept");
    reply.send(None).unwrap();
    generation.await.unwrap().unwrap();

    // The context fills first: the next request waits for the summary already being written.
    let generation = run(RunId::new());
    let (_, reply) = next!();
    reply.send(Some(850_000)).unwrap();
    let (_, reply) = next!();
    started.notified().await;
    reply.send(Some(950_000)).unwrap();
    while runtime.compaction(seat).is_none() {
        tokio::task::yield_now().await;
    }
    assert!(requests.try_recv().is_err());
    gate.add_permits(1);
    let (request, reply) = next!();
    assert!(summarized(&request));
    reply.send(None).unwrap();
    generation.await.unwrap().unwrap();

    // A summary outlasts its run, and the next run uses it.
    let generation = run(RunId::new());
    let (_, reply) = next!();
    reply.send(Some(850_000)).unwrap();
    let (_, reply) = next!();
    started.notified().await;
    reply.send(None).unwrap();
    generation.await.unwrap().unwrap();
    gate.add_permits(1);
    summary_written(&runtime, project, seat).await;
    let generation = run(RunId::new());
    let (request, reply) = next!();
    assert!(summarized(&request));
    reply.send(None).unwrap();
    generation.await.unwrap().unwrap();

    // Stop also stops the summary.
    let stopped = RunId::new();
    let generation = run(stopped);
    let (_, reply) = next!();
    reply.send(Some(850_000)).unwrap();
    let (_, _reply) = next!();
    started.notified().await;
    runtime.cancel(stopped).await.unwrap();
    assert!(generation.await.unwrap().is_err());
    cancelled.notified().await;
    assert!(runtime.inner.pending_summaries.lock().unwrap().is_empty());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
