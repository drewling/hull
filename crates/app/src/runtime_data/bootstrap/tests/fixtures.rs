use hull_core::CreateWorkInput;
use hull_core::{
    CommandId, ContentBlock, ContentHash, Message, MessageId, ProjectId, ProjectRelativePath, Role,
    RunId, Scope, SeatId, SourceRevision, TaskId,
};
use hull_runtime::Store;
use hull_runtime::testing::{ScriptedProvider, text_turn};
use hull_runtime::{
    ConfiguredRouteSummary, HostProviderRouteSettings, ProviderRegistration, Runtime,
};
use hull_runtime::{CredentialRef, ProviderId, Route, RouteId};
use std::{
    future::Future,
    pin::pin,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
    thread,
    time::{Duration, Instant},
};

use super::super::{RuntimeProjectData, WorkStartPlan};

pub(super) struct ComposerStartFixture {
    pub(super) executor: tokio::runtime::Runtime,
    pub(super) runtime: Runtime,
    pub(super) store: Store,
    pub(super) data: RuntimeProjectData,
    pub(super) project: ProjectId,
    pub(super) root: std::path::PathBuf,
    pub(super) owner: SeatId,
    task: TaskId,
    pub(super) provider: Arc<ScriptedProvider>,
    pub(super) provider_started: Arc<tokio::sync::Notify>,
    pub(super) provider_release: Arc<tokio::sync::Notify>,
    _temp_dir: tempfile::TempDir,
}

impl ComposerStartFixture {
    pub(super) fn new() -> Self {
        let temp_dir = tempfile::Builder::new()
            .prefix("hull-start-proof-")
            .tempdir()
            .expect("isolated start proof directory");
        let root = temp_dir.path().to_path_buf();
        let project = ProjectId::new();
        let owner = SeatId::new();
        let task = TaskId::new();
        let route_id = RouteId::from("composer-start-proof-route");
        let source = SourceRevision::new(
            ProjectRelativePath::new("routes/composer-start-proof.toml").unwrap(),
            ContentHash::sha256(b"composer start route"),
        );
        let provider_started = Arc::new(tokio::sync::Notify::new());
        let provider_release = Arc::new(tokio::sync::Notify::new());
        let provider = Arc::new(
            ScriptedProvider::new(vec![text_turn("Started reply")])
                .with_input_tokens(1)
                .with_gate(provider_started.clone(), provider_release.clone()),
        );
        let (runtime, store, executor) =
            Self::runtime(&root, project, route_id.clone(), provider.clone());
        let route_settings = HostProviderRouteSettings {
            default_route: Some(route_id.clone()),
            route_source: Some(source),
            request_defaults: Vec::new(),
            configured_routes: vec![route_id.clone()],
            route_summaries: vec![ConfiguredRouteSummary {
                id: route_id,
                provider_id: "fixture-provider".into(),
                credential_route: None,
                model: "fixture-model".into(),
                provider_name: "OpenAI",
                oauth_provider: None,
                has_credential_metadata: true,
            }],
            provider_config_unavailable: false,
        };
        runtime
            .set_initial_host_provider_route_settings(route_settings.clone())
            .unwrap();
        let data = Self::project_data(runtime.clone(), &executor, project, route_settings);
        Self {
            executor,
            runtime,
            store,
            data,
            project,
            root,
            owner,
            task,
            provider,
            provider_started,
            provider_release,
            _temp_dir: temp_dir,
        }
    }

    fn runtime(
        root: &std::path::Path,
        project: ProjectId,
        route_id: RouteId,
        provider: Arc<ScriptedProvider>,
    ) -> (Runtime, Store, tokio::runtime::Runtime) {
        let route = Route::new(
            route_id,
            ProviderId::from("composer-start-proof-provider"),
            "https://example.invalid",
            "fixture-model",
            Some(CredentialRef::from("fixture-credential")),
        );
        let store = Store::open(root.join("hull.sqlite")).unwrap();
        let runtime = Runtime::new(
            store.clone(),
            root.join("artifacts"),
            vec![route],
            vec![ProviderRegistration {
                id: ProviderId::from("composer-start-proof-provider"),
                name: "Start proof provider".into(),
                adapter: provider,
            }],
        )
        .unwrap();
        let executor = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        executor
            .block_on(runtime.create_project(
                CommandId::new(),
                project,
                "Start proof".into(),
                root.to_path_buf(),
            ))
            .unwrap();
        (runtime, store, executor)
    }

    fn project_data(
        runtime: Runtime,
        executor: &tokio::runtime::Runtime,
        project: ProjectId,
        route_settings: HostProviderRouteSettings,
    ) -> RuntimeProjectData {
        RuntimeProjectData {
            host: super::super::RuntimeHostData::for_test(
                runtime,
                executor.handle().clone(),
                project,
                route_settings,
            ),
            project,
            project_name: "Start proof".into(),
            root_recovery_test_gate: Arc::new(std::sync::Mutex::new(None)),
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
        }
    }

    pub(super) fn requested_text(&self) -> Option<String> {
        self.provider.requests(|requests| {
            requests.last().map(|request| {
                request
                    .messages
                    .iter()
                    .flat_map(Message::content)
                    .filter_map(|block| match block {
                        ContentBlock::Text { text } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
        })
    }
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
        thread::park_timeout(deadline.saturating_duration_since(Instant::now()));
    }
}
