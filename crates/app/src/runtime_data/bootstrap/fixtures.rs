use futures_util::{StreamExt, stream};
use hull_core::{
    AttemptId, CommandId, ContentBlock, ContentHash, Message, MessageId, ProjectId,
    ProjectRelativePath, QueueItemId, Role, RunId, Scope, SeatId, SourceRevision, TaskId,
};
use hull_runtime::{
    Capability, CapabilityAvailability, CapabilityRequirements, CredentialRef, Provider,
    ProviderError, ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderStream,
    Route, RouteCapabilities, RouteId,
};
use hull_runtime::{
    ConfiguredRouteSummary, HostProviderRouteSettings, ProviderRegistration, Runtime,
    RuntimeCommand,
};
use hull_runtime::{CreateWorkInput, Store};
use std::{
    fs,
    future::Future,
    pin::pin,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
    thread,
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::super::{ReadTracker, Reads, RuntimeProjectData, WorkStartPlan};

pub(super) struct StartProofProvider {
    requested: Arc<std::sync::Mutex<Option<String>>>,
    started: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
}

impl Provider for StartProofProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let requested = self.requested.clone();
        let started = self.started.clone();
        let release = self.release.clone();
        Box::pin(async move {
            *requested.lock().unwrap() = Some(
                request
                    .messages()
                    .iter()
                    .flat_map(|message| message.content().iter())
                    .filter_map(|block| match block {
                        ContentBlock::Text { text } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
            started.notify_one();
            let tail = stream::once(async move {
                release.notified().await;
                Ok(ProviderEvent::Completed)
            });
            Ok(Box::pin(
                stream::iter([Ok(ProviderEvent::TextDelta("Started reply".into()))]).chain(tail),
            ) as ProviderStream)
        })
    }
}

pub(super) struct ComposerStartFixture {
    pub(super) root: std::path::PathBuf,
    pub(super) executor: tokio::runtime::Runtime,
    pub(super) runtime: Runtime,
    pub(super) store: Store,
    pub(super) data: RuntimeProjectData,
    pub(super) project: ProjectId,
    pub(super) owner: SeatId,
    task: TaskId,
    pub(super) requested: Arc<std::sync::Mutex<Option<String>>>,
    pub(super) provider_started: Arc<tokio::sync::Notify>,
    pub(super) provider_release: Arc<tokio::sync::Notify>,
}

impl ComposerStartFixture {
    pub(super) fn new() -> Self {
        let root = std::env::temp_dir().join(format!("hull-start-proof-{}", Uuid::now_v7()));
        fs::create_dir_all(&root).unwrap();
        let project = ProjectId::new();
        let owner = SeatId::new();
        let task = TaskId::new();
        let route_id = RouteId::from("composer-start-proof-route");
        let source = SourceRevision::new(
            ProjectRelativePath::new("routes/composer-start-proof.toml").unwrap(),
            ContentHash::sha256(b"composer start route"),
        );
        let route = Route::new(
            route_id.clone(),
            ProviderId::from("composer-start-proof-provider"),
            "https://example.invalid",
            "fixture-model",
            Some(CredentialRef::from("fixture-credential")),
            RouteCapabilities {
                required: CapabilityRequirements::from_iter([Capability::Streaming]),
                available: CapabilityAvailability::from_iter([Capability::Streaming]),
            },
        );
        let requested = Arc::new(std::sync::Mutex::new(None));
        let provider_started = Arc::new(tokio::sync::Notify::new());
        let provider_release = Arc::new(tokio::sync::Notify::new());
        let store = Store::open(root.join("hull.sqlite")).unwrap();
        let runtime = Runtime::new(
            store.clone(),
            root.join("artifacts"),
            vec![route],
            vec![ProviderRegistration {
                id: ProviderId::from("composer-start-proof-provider"),
                name: "Start proof provider".into(),
                adapter: Arc::new(StartProofProvider {
                    requested: requested.clone(),
                    started: provider_started.clone(),
                    release: provider_release.clone(),
                }),
            }],
        )
        .unwrap();
        let executor = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        executor
            .block_on(runtime.submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "Start proof".into(),
                root: Some(root.clone()),
            }))
            .unwrap();
        let data = RuntimeProjectData {
            host: super::super::RuntimeHostData {
                runtime: runtime.clone(),
                project_contexts: project_context_registry(project, runtime.clone()),
                executor: executor.handle().clone(),
                tracker: Arc::new(ReadTracker {
                    reads: std::sync::Mutex::new(Reads {
                        accepting: true,
                        active: 0,
                        foreground: 0,
                    }),
                    changed: tokio::sync::Notify::new(),
                }),
                event_page_wait_started: Arc::new(std::sync::Mutex::new(None)),
                event_subscribed_cursor: Arc::new(std::sync::Mutex::new(None)),
                fail_next_event_page: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                event_projection_barrier: Arc::new(std::sync::Mutex::new(None)),
                event_apply_result: Arc::new(std::sync::Mutex::new(None)),
                route_settings: HostProviderRouteSettings {
                    default_route: Some(route_id.clone()),
                    route_source: Some(source),
                    request_defaults: Vec::new(),
                    configured_routes: vec![route_id.clone()],
                    route_summaries: vec![ConfiguredRouteSummary {
                        id: route_id,
                        provider_id: "fixture-provider".into(),
                        model: "fixture-model".into(),
                        provider_name: "OpenAI",
                        oauth_provider: None,
                        has_credential_metadata: true,
                    }],
                },
            },
            project,
            project_name: "Start proof".into(),
        };
        Self {
            root,
            executor,
            runtime,
            store,
            data,
            project,
            owner,
            task,
            requested,
            provider_started,
            provider_release,
        }
    }

    pub(super) fn plan(&self, authored: &str) -> WorkStartPlan {
        WorkStartPlan {
            create: CreateWorkInput {
                command_id: CommandId::new(),
                task: self.task,
                scope: Scope::new(self.project, None, None).unwrap(),
                title: "Say only: Started reply".into(),
                outcome: "A different outcome field that is not the prompt".into(),
                done_condition: "The requested output is returned".into(),
                first_obligation: QueueItemId::new(),
                owner: self.owner,
                source_revision: None,
            },
            seat_request_id: CommandId::new(),
            explicit_seat: None,
            authored_message: Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: authored.into(),
                }],
            ),
            pin_command: CommandId::new(),
            run: RunId::new(),
            attempt: AttemptId::new(),
            generate_command: CommandId::new(),
        }
    }
}

fn project_context_registry(
    project: ProjectId,
    runtime: Runtime,
) -> Arc<super::super::ProjectRuntimeContexts> {
    Arc::new(super::super::ProjectRuntimeContexts::for_test(
        project,
        runtime,
        HostProviderRouteSettings::default(),
    ))
}

struct ThreadWake(thread::Thread);

impl Wake for ThreadWake {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.unpark();
    }
}

pub(crate) fn block_on_without_tokio<F: Future>(future: F) -> F::Output {
    let waker = Waker::from(Arc::new(ThreadWake(thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut future = pin!(future);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut context) {
            return output;
        }
        assert!(
            Instant::now() < deadline,
            "Runtime bridge did not wake the GPUI-side task"
        );
        thread::park_timeout(Duration::from_millis(50));
    }
}
