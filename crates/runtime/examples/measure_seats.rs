//! Runs one Runtime with N seats against a scripted provider so `scripts/measure-seats` can sample
//! its memory and CPU. Prints `PHASE <name>` lines on stdout; the driver samples between them.
//!
//! Usage: `measure_seats <scratch-dir> <seats> <idle-secs> <rounds> [periods | seed-only]`. With
//! `seed-only` it writes the seats to `<scratch-dir>/data` and exits, so the driver can open them in
//! the app. Each seat runs `rounds` `project.read_file` tool calls in one run, then answers. The
//! provider never waits, so the work phase shows Hull's own cost per turn, not model latency.
//!
//! With `periods` above one, the same process then alternates idle periods and further work periods,
//! each a new task and run per seat. After every period it prints a `PERIOD` line with the live heap
//! bytes (a counting allocator, so retained allocations are separate from allocator high-water RSS),
//! the peak live bytes during the period and the completed runs, tasks and tool calls.
//!
//! Environment knobs for long-run comparisons: `MEASURE_RESULT_BYTES` sizes the file each tool call
//! reads (default 2048, inline reads stop at 128 KiB), `MEASURE_HOOK=1` adds a user `PostToolUse` hook
//! that reads and drops its input (use 0 for the same host context without a hook).
//! `MEASURE_IMAGES=N` attaches N PNGs of `MEASURE_IMAGE_BYTES` (default 262144) to each run's first message, so each round has attachments to load.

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
    alloc::{GlobalAlloc, Layout, System},
    fs,
    io::Write,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

/// Counts live heap bytes and their peak since the last reset.
struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grow(bytes: usize) {
    let live = LIVE.fetch_add(bytes, Ordering::Relaxed) + bytes;
    PEAK.fetch_max(live, Ordering::Relaxed);
}

// SAFETY: every call forwards to `System` with the same layout; the counters only observe sizes.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's contract for `alloc` is forwarded unchanged.
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            grow(layout.size());
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
        // SAFETY: `pointer` and `layout` come from a matching `alloc` call.
        unsafe { System.dealloc(pointer, layout) };
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: the caller's contract for `realloc` is forwarded unchanged.
        let moved = unsafe { System.realloc(pointer, layout, new_size) };
        if !moved.is_null() {
            LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
            grow(new_size);
        }
        moved
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Answers with one `project.read_file` call until the run holds `rounds` of them since its last
/// user message. It keeps no request history, so the measured memory is Hull's, not a test double's.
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
        let messages = request.messages();
        let since_user = messages
            .iter()
            .rposition(|message| message.role() == Role::User)
            .map_or(messages.len(), |last| messages.len() - last - 1);
        let events = if since_user < 2 * self.rounds {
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
        format!("usage: measure_seats <scratch-dir> <seats> <idle-secs> <rounds> [periods | seed-only]; bad {name}").into()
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
    let env_number = |name: &str, default: usize| {
        std::env::var(name)
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(default)
    };
    fs::write(
        root.join("file.txt"),
        "measure ".repeat(env_number("MEASURE_RESULT_BYTES", 2048) / 8),
    )?;
    let hook = std::env::var("MEASURE_HOOK").ok();
    if hook.as_deref() == Some("1") {
        fs::create_dir_all(scratch.join("data"))?;
        fs::write(
            scratch.join("data/hooks.json"),
            r#"{"hooks":{"PostToolUse":[{"hooks":[{"type":"command","command":"cat >/dev/null"}]}]}}"#,
        )?;
    }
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
        if hook.is_some() {
            Some(
                hull_runtime::capture_login_shell_environment(
                    std::path::Path::new("/bin/sh"),
                    vec![
                        ("HOME".into(), scratch.as_os_str().to_owned()),
                        ("PATH".into(), "/usr/bin:/bin".into()),
                    ],
                    tokio_util::sync::CancellationToken::new(),
                )
                .await?,
            )
        } else {
            None
        },
    )
    .await?;
    runtime
        .create_project(project, "Measure".into(), root.clone())
        .await?;
    if hook.is_some() {
        runtime
            .register_host_project_context(&scratch.join("data"), project)
            .await?;
    }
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
    let periods: usize = match args.get(4) {
        Some(_) => arg(&args, 4, "periods")?,
        None => 1,
    };
    phase("idle");
    tokio::time::sleep(Duration::from_secs(idle)).await;

    let images = env_number("MEASURE_IMAGES", 0);
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.resize(env_number("MEASURE_IMAGE_BYTES", 262_144), 0);
    let png: Arc<[u8]> = Arc::from(png);
    let (mut tasks, mut runs_done) = (work.len(), 0);
    for period in 1..=periods {
        if period > 1 {
            for (seat, task) in &mut work {
                *task = TaskId::new();
                runtime
                    .create_task(project, *task, "Read the file again".into(), *seat)
                    .await?;
            }
            tasks += work.len();
        }
        PEAK.store(LIVE.load(Ordering::Relaxed), Ordering::Relaxed);
        phase(&format!("work-{period}"));
        let mut attachments = Vec::new();
        for _ in 0..work.len() * images {
            attachments.push(
                runtime
                    .write_image_attachment(png.clone(), "image/png".into())
                    .await?,
            );
        }
        let runs = work.iter().enumerate().map(|(index, &(seat, task))| {
            let execution = SeatMessageExecution {
                run: RunId::new(),
                work: Some((Scope::of_project(project), task)),
                route: route.clone(),
                max_output_tokens: Some(64),
            };
            let mut content = vec![ContentBlock::Text {
                text: "read the file".into(),
            }];
            content.extend(
                attachments[index * images..(index + 1) * images]
                    .iter()
                    .map(|artifact| ContentBlock::Image {
                        artifact: artifact.clone(),
                    }),
            );
            let message = Message::new(MessageId::new(), Role::User, content);
            runtime.generate(seat, execution, vec![message], None)
        });
        for result in futures_util::future::join_all(runs).await {
            result?;
            runs_done += 1;
        }
        period_report("work", period, tasks, runs_done, &tool_calls);
        phase(&format!("rest-{period}"));
        PEAK.store(LIVE.load(Ordering::Relaxed), Ordering::Relaxed);
        if periods > 1 {
            tokio::time::sleep(Duration::from_secs(idle)).await;
        }
        period_report("rest", period, tasks, runs_done, &tool_calls);
    }
    phase(&format!(
        "done tool_calls={}",
        tool_calls.load(Ordering::Relaxed)
    ));
    runtime.shutdown(ShutdownMode::Drain).await?;
    Ok(())
}

/// One machine-readable line per period: what finished and what the heap holds.
fn period_report(kind: &str, period: usize, tasks: usize, runs: usize, tool_calls: &AtomicUsize) {
    println!(
        "PERIOD {kind} {period} tasks={tasks} runs={runs} tool_calls={} live_bytes={} peak_live_bytes={}",
        tool_calls.load(Ordering::Relaxed),
        LIVE.load(Ordering::Relaxed),
        PEAK.load(Ordering::Relaxed),
    );
    std::io::stdout().flush().ok();
}
