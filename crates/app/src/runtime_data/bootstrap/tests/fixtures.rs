use hull_core::CreateWorkInput;
use hull_core::{ContentBlock, Message, MessageId, ProjectId, Role, RunId, Scope, SeatId, TaskId};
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
        let provider_started = Arc::new(tokio::sync::Notify::new());
        let provider_release = Arc::new(tokio::sync::Notify::new());
        let provider = Arc::new(
            ScriptedProvider::new(vec![text_turn("Started reply")])
                .with_input_tokens(1)
                .with_gate(provider_started.clone(), provider_release.clone()),
        );
        let (runtime, executor) = Self::runtime(&root, project, route_id.clone(), provider.clone());
        let route_settings = HostProviderRouteSettings {
            default_route: Some(route_id.clone()),
            request_defaults: Vec::new(),
            configured_routes: vec![route_id.clone()],
            route_summaries: vec![ConfiguredRouteSummary {
                enabled: true,
                id: route_id,
                provider_id: "fixture-provider".into(),
                credential_route: None,
                model: "fixture-model".into(),
                provider_name: "OpenAI",
                oauth_provider: None,
                supports_effort: true,
                allows_keyless: false,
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
    ) -> (Runtime, tokio::runtime::Runtime) {
        let route = Route::new(
            route_id,
            ProviderId::from("composer-start-proof-provider"),
            "https://example.invalid",
            "fixture-model",
            Some(CredentialRef::from("fixture-credential")),
        );
        let executor = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let questions = ProviderId::from("profile-question-fixture");
        let rewrite = ProviderId::from("profile-rewrite-fixture");
        // Profile setup uses separate routes so it does not consume the gated provider's turns.
        let runtime = executor
            .block_on(Runtime::open_with_providers(
                root,
                vec![
                    route,
                    Route::new(
                        RouteId::from("host-wake-test"),
                        questions.clone(),
                        "https://example.invalid",
                        "fixture-model",
                        None,
                    ),
                    Route::new(
                        RouteId::from("profile-rewrite-fixture"),
                        rewrite.clone(),
                        "https://example.invalid",
                        "fixture-model",
                        None,
                    ),
                ],
                vec![
                    ProviderRegistration {
                        id: ProviderId::from("composer-start-proof-provider"),
                        name: "Start proof provider".into(),
                        adapter: provider,
                    },
                    ProviderRegistration {
                        id: questions,
                        name: "Profile question fixture".into(),
                        adapter: super::super::test_support::routed_question_provider(),
                    },
                    ProviderRegistration {
                        id: rewrite,
                        name: "Profile rewrite fixture".into(),
                        adapter: Arc::new(ScriptedProvider::new(vec![text_turn(
                            "Saved preference",
                        )])),
                    },
                ],
            ))
            .unwrap();
        executor
            .block_on(runtime.create_project(project, "Start proof".into(), root.to_path_buf()))
            .unwrap();
        (runtime, executor)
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
        }
    }

    pub(super) fn plan(&self, authored: &str) -> WorkStartPlan {
        WorkStartPlan {
            create: CreateWorkInput {
                task: self.task,
                scope: Scope::new(self.project, None, None).unwrap(),
                title: "Say only: Started reply".into(),
                outcome: "A different outcome field that is not the prompt".into(),
                done_condition: "The requested output is returned".into(),
                owner: self.owner,
            },
            explicit_seat: None,
            authored_message: Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: authored.into(),
                }],
            ),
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
