//! Runs one Runtime with N seats against a scripted provider so `scripts/measure-seats` can sample
//! its memory and CPU. Prints `PHASE <name>` lines on stdout; the driver samples between them.
//!
//! Usage: `measure_seats <scratch-dir> <seats> <idle-secs> <rounds> [seed-only]`. With `seed-only` it
//! writes the seats to `<scratch-dir>/data` and exits, so the driver can open them in the app.
//! Each seat runs `rounds`
//! `project.read_file` tool calls in one run, then answers. The provider never waits, so the work phase
//! shows Hull's own cost per turn, not model latency.

use futures_util::stream;
use hull_core::{
    ContentBlock, Message, MessageId, ProjectId, ProviderCallId, Role, RunId, Scope, SeatId, TaskId,
};
use hull_providers::{
    Provider, ProviderError, ProviderEvent, ProviderFuture, ProviderId, ProviderRequest,
    ProviderStream, Route, RouteId,
};
use hull_runtime::{
    ProviderRegistration, Runtime, SeatMessageExecution, ShutdownMode, ToolRegistration,
};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

/// Answers with one `project.read_file` call until the transcript holds `rounds` of them. It keeps
/// no request history, so the measured memory is Hull's, not a test double's.
struct ReadLoop {
    rounds: usize,
    tool_calls: Arc<AtomicUsize>,
}

impl Provider for ReadLoop {
    fn stream(
        &self,
        request: ProviderRequest,
        _cancellation: tokio_util::sync::CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let call = self.tool_calls.load(Ordering::Relaxed);
        let events = if request.messages().len() < 1 + 2 * self.rounds {
            self.tool_calls.fetch_add(1, Ordering::Relaxed);
            let Ok(id) = ProviderCallId::new(format!("call-{call}")) else {
                return Box::pin(async { Err(ProviderError::InvalidRequest) });
            };
            let arguments = serde_json::json!({"path": "file.txt"});
            vec![
                Ok(ProviderEvent::ToolCallStarted {
                    index: 0,
                    provider_call_id: id.clone(),
                    name: "project.read_file".into(),
                }),
                Ok(ProviderEvent::ToolCallComplete {
                    index: 0,
                    provider_call_id: id,
                    name: "project.read_file".into(),
                    wire_name: "project.read_file".into(),
                    arguments,
                }),
                Ok(ProviderEvent::Completed),
            ]
        } else {
            vec![
                Ok(ProviderEvent::TextDelta("done".into())),
                Ok(ProviderEvent::Completed),
            ]
        };
        Box::pin(async move { Ok(Box::pin(stream::iter(events)) as ProviderStream) })
    }
}

fn phase(name: &str) {
    println!("PHASE {name}");
    std::io::stdout().flush().ok();
}

type Failure = Box<dyn std::error::Error + Send + Sync>;

fn arg<T: std::str::FromStr>(args: &[String], index: usize, name: &str) -> Result<T, Failure> {
    args.get(index).and_then(|value| value.parse().ok()).ok_or_else(|| {
        format!("usage: measure_seats <scratch-dir> <seats> <idle-secs> <rounds> [seed-only]; bad {name}").into()
    })
}

#[tokio::main]
async fn main() -> Result<(), Failure> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let scratch: PathBuf = arg(&args, 0, "scratch-dir")?;
    let seats: usize = arg(&args, 1, "seats")?;
    let idle: u64 = arg(&args, 2, "idle-secs")?;
    let rounds: usize = arg(&args, 3, "rounds")?;

    let root = scratch.join("project");
    fs::create_dir_all(&root)?;
    fs::write(root.join("file.txt"), "measure ".repeat(256))?;
    let project = ProjectId::new();
    let provider_id = ProviderId::from("measure");
    let route = RouteId::from("measure-route");
    let tool_calls = Arc::new(AtomicUsize::new(0));
    let provider = ReadLoop {
        rounds,
        tool_calls: tool_calls.clone(),
    };
    let runtime = Runtime::open_with_tools(
        &scratch.join("data"),
        vec![Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "measure-model",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "Scripted".into(),
            adapter: Arc::new(provider),
        }],
        vec![ToolRegistration::project_file_read(project, &root)],
        None,
    )
    .await?;
    runtime
        .create_project(project, "Measure".into(), root.clone())
        .await?;
    let mut work = Vec::new();
    for index in 0..seats {
        let (seat, task) = (SeatId::new(), TaskId::new());
        runtime
            .create_seat(project, seat, format!("Seat {index}"), "worker".into())
            .await?;
        runtime
            .create_task(project, task, "Read the file".into(), seat)
            .await?;
        work.push((seat, task));
    }

    if args.get(4).is_some_and(|mode| mode == "seed-only") {
        runtime.shutdown(ShutdownMode::Drain).await?;
        return Ok(());
    }
    phase("idle");
    tokio::time::sleep(Duration::from_secs(idle)).await;

    phase("work");
    let runs = work.into_iter().map(|(seat, task)| {
        let execution = SeatMessageExecution {
            run: RunId::new(),
            work: Some((Scope::of_project(project), task)),
            route: route.clone(),
            max_output_tokens: Some(64),
        };
        let message = Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "read the file".into(),
            }],
        );
        runtime.generate(seat, execution, vec![message], None)
    });
    for result in futures_util::future::join_all(runs).await {
        result?;
    }
    phase(&format!(
        "done tool_calls={}",
        tool_calls.load(Ordering::Relaxed)
    ));
    runtime.shutdown(ShutdownMode::Drain).await?;
    Ok(())
}
