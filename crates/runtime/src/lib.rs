//! Headless Runtime facade for durable provider-only generation.
//!
//! The Store is synchronous. Every call is run on Tokio's blocking pool behind a bounded
//! semaphore so `SQLite` never blocks an async executor thread. Provider output is provisional
//! until its artifact and transcript reference are committed.

use futures_util::StreamExt;
use hull_core::{
    ArtifactRef, AttemptId, AttemptRouteSnapshot, AttemptState, CommandId, ContentBlock,
    ContentHash, EventCursor, Message, MessageId, OwnerFence, ProjectId, ProjectRelativePath,
    QueueItemId, Role, RunId, RunState, Scope, SeatId, SourceRevision, TaskId, TerminalReason,
    Timestamp, TokenUsage, UsageRecord, UsageRoute, UsageStatus,
};
use hull_providers::{
    Capability, DisclosureCategory, Provider, ProviderError, ProviderEvent, ProviderId,
    ProviderRequest, ProviderStream, Route, RouteId,
};
use hull_store::{
    CommitReceipt, EventPage, GeneratePayloadHashV1, OwnerLease, SnapshotWithCursor, Store,
    StoreError,
};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use thiserror::Error;
use tokio::{
    sync::{Mutex as AsyncMutex, Semaphore, broadcast},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

const STORE_CONCURRENCY: usize = 4;
const OWNER_LEASE_SECONDS: i64 = 300;
const OWNER_RENEW_INTERVAL_SECONDS: u64 = 60;
const PROVISIONAL_CAPACITY: usize = 128;

/// Stable public receipt returned by accepted commands.
pub type CommandReceipt = CommitReceipt;

/// Runtime facade errors intentionally avoid provider wire detail, request content, and credentials.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum RuntimeError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("provider operation failed: {0}")]
    Provider(#[from] ProviderError),
    #[error("runtime is shutting down")]
    ShuttingDown,
    #[error("run is not active in this Runtime")]
    RunNotActive,
    #[error("requested provider route is not configured")]
    UnknownRoute,
    #[error("configured route or adapter does not satisfy required capabilities")]
    UnsupportedCapability,
    #[error("route does not approve project data disclosure")]
    DisclosureNotApproved,
    #[error("provider proposed a tool call, which F5a1 does not execute")]
    ToolsNotSupported,
    #[error("provider stream ended without a Completed event")]
    IncompleteStream,
    #[error("provider stream output could not be durably written")]
    ArtifactWrite,
    #[error("blocking Store worker failed")]
    StoreWorkerFailed,
    #[error("Generate command payload could not be encoded")]
    CommandPayloadEncoding,
    #[error("provisional event subscribers lagged behind the bounded stream")]
    SubscriberLagged,
}

/// Commands implemented by the initial provider-only Runtime facade.
///
/// Seat creation is intentionally absent: hull-store currently has no create-seat transaction.
/// A caller supplies a `SeatId` as the owner of a task; this does not assert that a seat roster row
/// exists. F5a1 does not expose executable tools.
pub enum RuntimeCommand {
    CreateProject {
        command_id: CommandId,
        project: ProjectId,
        name: String,
    },
    CreateTask {
        command_id: CommandId,
        project: ProjectId,
        task: TaskId,
        title: String,
        queue_item: QueueItemId,
        owner: SeatId,
    },
    Generate {
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        scope: Scope,
        owner: SeatId,
        route: RouteId,
        route_source: SourceRevision,
        messages: Vec<Message>,
        max_output_tokens: Option<u32>,
    },
    Cancel {
        command_id: CommandId,
        run: RunId,
    },
}

/// Shutdown behavior for active provider streams.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShutdownMode {
    /// Persist cancellation for every active run, then signal its provider token.
    CancelActive,
    /// Stop accepting new commands and wait for current generations to finish.
    Drain,
}

/// Result of an orderly shutdown request.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ShutdownReport {
    pub cancelled: usize,
    pub still_running: usize,
}

/// Replaceable, non-durable stream data. It is separate from the Store's `EventCursor` sequence.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProvisionalOutput {
    pub run: RunId,
    pub attempt: AttemptId,
    pub sequence: u64,
    pub text: String,
}

/// An adapter registration binds a provider identity to a concrete implementation.
#[derive(Clone)]
pub struct ProviderRegistration {
    pub id: ProviderId,
    pub name: String,
    pub adapter: Arc<dyn Provider>,
}

#[derive(Clone)]
struct ActiveRun {
    cancellation: CancellationToken,
    fence: OwnerFence,
    attempt: Option<AttemptId>,
    cancellation_committed: Arc<AtomicBool>,
    finalization: Arc<AsyncMutex<()>>,
}

struct RunReservation {
    inner: Arc<RuntimeInner>,
    run: RunId,
}

impl Drop for RunReservation {
    fn drop(&mut self) {
        if let Ok(mut reservations) = self.inner.reservations.lock() {
            reservations.remove(&self.run);
        }
    }
}

struct ActiveRunGuard {
    inner: Arc<RuntimeInner>,
    run: RunId,
}

struct LeaseHeartbeat {
    stop: CancellationToken,
    task: Option<JoinHandle<()>>,
}

impl LeaseHeartbeat {
    async fn stop(mut self) {
        self.stop.cancel();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for LeaseHeartbeat {
    fn drop(&mut self) {
        self.stop.cancel();
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl Drop for ActiveRunGuard {
    fn drop(&mut self) {
        if let Ok(mut active) = self.inner.active.lock() {
            active.remove(&self.run);
        }
        self.inner.changed.notify_one();
    }
}

struct RuntimeInner {
    store: Store,
    artifact_root: PathBuf,
    routes: HashMap<RouteId, Route>,
    providers: HashMap<ProviderId, ProviderRegistration>,
    store_permits: Arc<Semaphore>,
    active: Mutex<HashMap<RunId, ActiveRun>>,
    reservations: Mutex<HashSet<RunId>>,
    provisional: broadcast::Sender<ProvisionalOutput>,
    shutting_down: AtomicBool,
    changed: tokio::sync::Notify,
}

/// The only owner of the initial headless run loop.
#[derive(Clone)]
pub struct Runtime {
    inner: Arc<RuntimeInner>,
}

impl Runtime {
    /// Constructs a Runtime over a real Store, approved routes, provider adapters and artifact root.
    ///
    /// Duplicate route IDs or provider IDs are rejected. The artifact root is owned by the caller
    /// and must be a private application data directory.
    ///
    /// # Errors
    ///
    /// Returns [`RuntimeError::UnknownRoute`] when route or provider registrations contain
    /// duplicate IDs.
    pub fn new(
        store: Store,
        artifact_root: impl Into<PathBuf>,
        routes: Vec<Route>,
        providers: Vec<ProviderRegistration>,
    ) -> Result<Self, RuntimeError> {
        let mut route_map = HashMap::new();
        for route in routes {
            if route_map.insert(route.id.clone(), route).is_some() {
                return Err(RuntimeError::UnknownRoute);
            }
        }
        let mut provider_map = HashMap::new();
        for provider in providers {
            if provider_map.insert(provider.id.clone(), provider).is_some() {
                return Err(RuntimeError::UnknownRoute);
            }
        }
        let (provisional, _) = broadcast::channel(PROVISIONAL_CAPACITY);
        Ok(Self {
            inner: Arc::new(RuntimeInner {
                store,
                artifact_root: artifact_root.into(),
                routes: route_map,
                providers: provider_map,
                store_permits: Arc::new(Semaphore::new(STORE_CONCURRENCY)),
                active: Mutex::new(HashMap::new()),
                reservations: Mutex::new(HashSet::new()),
                provisional,
                shutting_down: AtomicBool::new(false),
                changed: tokio::sync::Notify::new(),
            }),
        })
    }

    /// Receives bounded provisional generation output. Durable lifecycle and usage are read through
    /// `snapshot` and `events_after`; lagged provisional text may be omitted by design.
    #[must_use]
    pub fn subscribe_provisional(&self) -> broadcast::Receiver<ProvisionalOutput> {
        self.inner.provisional.subscribe()
    }

    /// Submits one project, task, generation or cancellation command.
    ///
    /// # Errors
    ///
    /// Returns a Store, provider, routing, shutdown, or artifact error when the command cannot be
    /// safely accepted or finalized.
    pub async fn submit(&self, command: RuntimeCommand) -> Result<CommandReceipt, RuntimeError> {
        if self.inner.shutting_down.load(Ordering::Acquire) {
            return Err(RuntimeError::ShuttingDown);
        }
        match command {
            RuntimeCommand::CreateProject {
                command_id,
                project,
                name,
            } => {
                self.store_call(move |store| store.create_project(command_id, project, &name))
                    .await
            }
            RuntimeCommand::CreateTask {
                command_id,
                project,
                task,
                title,
                queue_item,
                owner,
            } => {
                self.store_call(move |store| {
                    store.create_task(command_id, project, task, &title, queue_item, owner)
                })
                .await
            }
            RuntimeCommand::Generate {
                command_id,
                run,
                attempt,
                task,
                scope,
                owner,
                route,
                route_source,
                messages,
                max_output_tokens,
            } => {
                self.generate(
                    command_id,
                    run,
                    attempt,
                    task,
                    scope,
                    owner,
                    route,
                    route_source,
                    messages,
                    max_output_tokens,
                )
                .await
            }
            RuntimeCommand::Cancel { command_id, run } => self.cancel(command_id, run).await,
        }
    }

    /// Returns the Store's coherent project task snapshot and durable cursor.
    ///
    /// Run/attempt lifecycle is represented by durable events and is not promoted to the full
    /// Slice04 `SeatViewSnapshot` contract by this initial provider-only API.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error if the project snapshot cannot be read.
    pub async fn snapshot(&self, project: ProjectId) -> Result<SnapshotWithCursor, RuntimeError> {
        self.store_call(move |store| store.snapshot(project)).await
    }

    /// Reads a bounded page of durable events strictly after `cursor`.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error if the event page cannot be read.
    pub async fn events_after(
        &self,
        project: ProjectId,
        cursor: EventCursor,
    ) -> Result<EventPage, RuntimeError> {
        self.store_call(move |store| store.events_after(project, cursor, 1_000))
            .await
    }

    /// Stops new work and either cancels or drains all active provider streams.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error if cancellation persistence or active-run
    /// bookkeeping fails.
    pub async fn shutdown(&self, mode: ShutdownMode) -> Result<ShutdownReport, RuntimeError> {
        self.inner.shutting_down.store(true, Ordering::Release);
        let active = self
            .inner
            .active
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .iter()
            .map(|(run, active)| (*run, active.clone()))
            .collect::<Vec<_>>();
        let mut cancelled = 0;
        if mode == ShutdownMode::CancelActive {
            for (run, active) in &active {
                let _finalization = active.finalization.lock().await;
                if self.cancel_persisted(*run, active).await.is_ok() {
                    cancelled += 1;
                }
            }
        }
        if mode == ShutdownMode::Drain {
            loop {
                let changed = self.inner.changed.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();
                if self
                    .inner
                    .active
                    .lock()
                    .map_err(|_| RuntimeError::StoreWorkerFailed)?
                    .is_empty()
                {
                    break;
                }
                changed.await;
            }
        }
        let still_running = self
            .inner
            .active
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .len();
        Ok(ShutdownReport {
            cancelled,
            still_running,
        })
    }

    async fn cancel(
        &self,
        command_id: CommandId,
        run: RunId,
    ) -> Result<CommandReceipt, RuntimeError> {
        let active = self
            .inner
            .active
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .get(&run)
            .cloned()
            .ok_or(RuntimeError::RunNotActive)?;
        let _finalization = active.finalization.lock().await;
        self.cancel_persisted_with_id(command_id, run, &active)
            .await
    }

    async fn cancel_persisted(&self, run: RunId, active: &ActiveRun) -> Result<(), RuntimeError> {
        self.cancel_persisted_with_id(CommandId::new(), run, active)
            .await
            .map(|_| ())
    }

    async fn cancel_persisted_with_id(
        &self,
        command_id: CommandId,
        run: RunId,
        active: &ActiveRun,
    ) -> Result<CommandReceipt, RuntimeError> {
        let fence = active.fence;
        let attempt = active.attempt;
        let receipt = self
            .store_call(move |store| {
                if let Some(attempt) = attempt {
                    store.cancel_run_attempt(command_id, run, attempt, fence)
                } else {
                    store.transition_run(command_id, run, RunState::Cancelled, fence)
                }
            })
            .await?;
        active.cancellation_committed.store(true, Ordering::Release);
        active.cancellation.cancel();
        Ok(receipt)
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    async fn generate(
        &self,
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        scope: Scope,
        owner: SeatId,
        route_id: RouteId,
        route_source: SourceRevision,
        messages: Vec<Message>,
        max_output_tokens: Option<u32>,
    ) -> Result<CommandReceipt, RuntimeError> {
        let payload_bytes = serde_json::to_vec(&(
            run,
            attempt,
            task,
            &scope,
            owner,
            route_id.as_str(),
            &route_source,
            &messages,
            max_output_tokens,
        ))
        .map_err(|_| RuntimeError::CommandPayloadEncoding)?;
        let external_payload_hash = GeneratePayloadHashV1(ContentHash::sha256(&payload_bytes));
        let hash_for_replay = external_payload_hash.clone();
        if let Some(admission) = self
            .store_call(move |store| store.replay_generate(command_id, &hash_for_replay))
            .await?
        {
            return Ok(admission.receipt);
        }

        let route = self
            .inner
            .routes
            .get(&route_id)
            .cloned()
            .ok_or(RuntimeError::UnknownRoute)?;
        if !route
            .available_capabilities
            .supports(&route.required_capabilities)
            || !route.available_capabilities.contains(Capability::Streaming)
            || route.required_capabilities.contains(Capability::ToolCalls)
        {
            return Err(RuntimeError::UnsupportedCapability);
        }
        if !route
            .allowed_disclosures
            .contains(DisclosureCategory::Project)
        {
            return Err(RuntimeError::DisclosureNotApproved);
        }
        let provider = self
            .inner
            .providers
            .get(&route.provider)
            .cloned()
            .ok_or(RuntimeError::UnknownRoute)?;
        let adapter_capabilities = provider.adapter.capabilities(&route);
        if !adapter_capabilities.supports(&route.required_capabilities)
            || !adapter_capabilities.contains(Capability::Streaming)
        {
            return Err(RuntimeError::UnsupportedCapability);
        }
        let expiry = Timestamp::from_utc(
            chrono::Utc::now() + chrono::Duration::seconds(OWNER_LEASE_SECONDS),
        );
        let admission_holder = format!("hull-runtime:{run}");
        let holder_for_admission = admission_holder.clone();
        let scope_for_admission = scope.clone();
        let route_source_for_admission = route_source.clone();
        let admission = self
            .store_call(move |store| {
                store.admit_generate(
                    command_id,
                    &external_payload_hash,
                    run,
                    attempt,
                    task,
                    &scope_for_admission,
                    vec![route_source_for_admission],
                    owner,
                    &holder_for_admission,
                    expiry,
                )
            })
            .await?;
        let hull_store::GenerateAdmission {
            receipt: admission_receipt,
            context,
            newly_admitted,
        } = admission;
        if !newly_admitted {
            return Ok(admission_receipt);
        }
        {
            let mut reservations = self
                .inner
                .reservations
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
            if !reservations.insert(run) {
                return Err(RuntimeError::RunNotActive);
            }
        }
        let reservation = RunReservation {
            inner: self.inner.clone(),
            run,
        };
        let lease = OwnerLease {
            fence: context.owner,
            expires_at: expiry,
        };
        let holder_for_lease = admission_holder;
        let provider_name = provider.name.clone();
        let model_name = route.model.clone();
        let route_snapshot = AttemptRouteSnapshot {
            provider: provider_name.clone(),
            route: route.id.as_str().to_owned(),
            model: route.model.clone(),
            source_revision: route_source,
            credential_ref: None,
        };
        self.store_call(move |store| {
            store.start_attempt(CommandId::new(), run, attempt, route_snapshot, lease.fence)
        })
        .await?;

        let cancellation = CancellationToken::new();
        let finalization = Arc::new(AsyncMutex::new(()));
        let active_run = ActiveRun {
            cancellation: cancellation.clone(),
            fence: lease.fence,
            attempt: Some(attempt),
            cancellation_committed: Arc::new(AtomicBool::new(false)),
            finalization: finalization.clone(),
        };
        {
            let mut active = self
                .inner
                .active
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
            if active.insert(run, active_run.clone()).is_some() {
                return Err(RuntimeError::RunNotActive);
            }
        }
        drop(reservation);
        let _active_guard = ActiveRunGuard {
            inner: self.inner.clone(),
            run,
        };
        let heartbeat =
            self.start_lease_heartbeat(lease.fence, holder_for_lease.clone(), cancellation.clone());

        let result = self
            .run_provider(
                run,
                attempt,
                route,
                provider.adapter.clone(),
                messages,
                max_output_tokens,
                cancellation.clone(),
            )
            .await;
        let (provider_error, text, tokens) = match result {
            Ok((text, tokens)) => (None, text, tokens),
            Err((error, text, tokens)) => (Some(error), text, tokens),
        };
        let _finalization = finalization.lock().await;
        let cancelled = cancellation.is_cancelled();
        let cancellation_committed = active_run.cancellation_committed.load(Ordering::Acquire);
        let completed = provider_error.is_none();
        let terminal_reason =
            if cancelled || matches!(provider_error, Some(ProviderError::Cancelled)) {
                TerminalReason::Cancelled
            } else if completed {
                TerminalReason::Completed
            } else {
                TerminalReason::Failed
            };
        let project = scope.project();
        let usage = UsageRecord {
            report_key: "provider-final".to_owned(),
            run,
            attempt,
            scope,
            seat: owner,
            route: UsageRoute {
                provider: provider_name,
                model: model_name,
                price_catalog_revision: None,
            },
            tokens,
            cost: None,
            status: if tokens.is_some() {
                UsageStatus::ProviderReported
            } else {
                UsageStatus::Unknown
            },
            terminal_reason,
        };
        self.store_call(move |store| store.record_usage(CommandId::new(), usage, lease.fence))
            .await?;

        let was_cancelled = cancelled || matches!(provider_error, Some(ProviderError::Cancelled));
        if completed && !was_cancelled {
            let artifact = self.write_transcript(project, run, attempt, text).await?;
            self.store_call(move |store| {
                store.commit_transcript(CommandId::new(), run, artifact, 1, lease.fence)
            })
            .await?;
        }
        let _terminal_receipt = if cancellation_committed {
            None
        } else {
            let attempt_state = if was_cancelled {
                AttemptState::Cancelled
            } else if completed {
                AttemptState::Completed
            } else {
                AttemptState::Failed
            };
            self.store_call(move |store| {
                store.transition_attempt(CommandId::new(), run, attempt, attempt_state, lease.fence)
            })
            .await?;
            let terminal_state = if was_cancelled {
                RunState::Cancelled
            } else if completed {
                RunState::Completed
            } else {
                RunState::Failed
            };
            Some(
                self.store_call(move |store| {
                    store.transition_run(CommandId::new(), run, terminal_state, lease.fence)
                })
                .await?,
            )
        };
        heartbeat.stop().await;
        let release_holder = holder_for_lease;
        self.store_call(move |store| store.release_owner(lease.fence, &release_holder))
            .await?;

        if was_cancelled {
            Err(RuntimeError::Provider(ProviderError::Cancelled))
        } else if let Some(error) = provider_error {
            Err(RuntimeError::Provider(error))
        } else {
            Ok(admission_receipt)
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_provider(
        &self,
        run: RunId,
        attempt: AttemptId,
        route: Route,
        adapter: Arc<dyn Provider>,
        messages: Vec<Message>,
        max_output_tokens: Option<u32>,
        cancellation: CancellationToken,
    ) -> Result<(String, Option<TokenUsage>), (ProviderError, String, Option<TokenUsage>)> {
        let request =
            ProviderRequest::new(run, attempt, route, messages, Vec::new(), max_output_tokens);
        let stream: ProviderStream = tokio::select! {
            () = cancellation.cancelled() => return Err((ProviderError::Cancelled, String::new(), None)),
            result = adapter.stream(request, cancellation.clone()) => match result {
                Ok(stream) => stream,
                Err(error) => return Err((error, String::new(), None)),
            }
        };
        let mut stream = stream;
        let mut text = String::new();
        let mut tokens = None;
        let mut sequence = 0_u64;
        let mut completed = false;
        loop {
            let next = tokio::select! {
                () = cancellation.cancelled() => return Err((ProviderError::Cancelled, text, tokens)),
                item = stream.next() => item,
            };
            match next {
                Some(Ok(ProviderEvent::TextDelta(delta))) => {
                    sequence = sequence.saturating_add(1);
                    text.push_str(&delta);
                    let _ = self.inner.provisional.send(ProvisionalOutput {
                        run,
                        attempt,
                        sequence,
                        text: delta,
                    });
                }
                Some(Ok(ProviderEvent::Usage(usage))) => tokens = Some(usage),
                Some(Ok(ProviderEvent::Completed)) => {
                    completed = true;
                    break;
                }
                Some(Ok(ProviderEvent::Incomplete)) => {
                    return Err((ProviderError::Protocol, text, tokens));
                }
                Some(Ok(
                    ProviderEvent::ToolCallStarted { .. }
                    | ProviderEvent::ToolCallArgumentsDelta { .. }
                    | ProviderEvent::ToolCallComplete { .. },
                )) => {
                    return Err((ProviderError::UnsupportedCapability, text, tokens));
                }
                Some(Err(error)) => return Err((error, text, tokens)),
                Some(Ok(_)) => return Err((ProviderError::UnsupportedCapability, text, tokens)),
                None => break,
            }
        }
        if completed {
            Ok((text, tokens))
        } else {
            Err((ProviderError::Protocol, text, tokens))
        }
    }

    async fn write_transcript(
        &self,
        project: ProjectId,
        run: RunId,
        attempt: AttemptId,
        text: String,
    ) -> Result<ArtifactRef, RuntimeError> {
        let message = Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::Text { text }],
        );
        let bytes = serde_json::to_vec(&message).map_err(|_| RuntimeError::ArtifactWrite)?;
        let path = ProjectRelativePath::new(format!("{project}/transcripts/{run}-{attempt}.json"))
            .map_err(|_| RuntimeError::ArtifactWrite)?;
        let full_path = self.inner.artifact_root.join(path.as_str());
        let hash = ContentHash::sha256(&bytes);
        tokio::task::spawn_blocking(move || write_artifact(&full_path, &bytes))
            .await
            .map_err(|_| RuntimeError::StoreWorkerFailed)??;
        Ok(ArtifactRef {
            path,
            content_hash: hash,
            media_type: Some("application/json".to_owned()),
        })
    }

    async fn store_call<T, F>(&self, operation: F) -> Result<T, RuntimeError>
    where
        T: Send + 'static,
        F: FnOnce(Store) -> Result<T, StoreError> + Send + 'static,
    {
        let permit = self
            .inner
            .store_permits
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| RuntimeError::ShuttingDown)?;
        let store = self.inner.store.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            operation(store)
        })
        .await
        .map_err(|_| RuntimeError::StoreWorkerFailed)?
        .map_err(RuntimeError::Store)
    }

    fn start_lease_heartbeat(
        &self,
        fence: OwnerFence,
        holder: String,
        cancellation: CancellationToken,
    ) -> LeaseHeartbeat {
        let runtime = self.clone();
        let stop = CancellationToken::new();
        let stop_task = stop.clone();
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    () = stop_task.cancelled() => return,
                    () = tokio::time::sleep(std::time::Duration::from_secs(OWNER_RENEW_INTERVAL_SECONDS)) => {}
                }
                let holder = holder.clone();
                let renewed = runtime
                    .store_call(move |store| {
                        let expires_at = Timestamp::from_utc(
                            chrono::Utc::now() + chrono::Duration::seconds(OWNER_LEASE_SECONDS),
                        );
                        store.renew_owner(fence, &holder, expires_at)
                    })
                    .await;
                if renewed.is_err() {
                    // The generation must stop if its persisted ownership can no longer be
                    // renewed. Its fenced terminal writes will then fail rather than claim a
                    // result after ownership moved elsewhere.
                    cancellation.cancel();
                    return;
                }
            }
        });
        LeaseHeartbeat {
            stop,
            task: Some(task),
        }
    }
}

fn write_artifact(final_path: &Path, bytes: &[u8]) -> Result<(), RuntimeError> {
    let parent = final_path.parent().ok_or(RuntimeError::ArtifactWrite)?;
    fs::create_dir_all(parent).map_err(|_| RuntimeError::ArtifactWrite)?;
    if final_path.exists() {
        let existing = fs::read(final_path).map_err(|_| RuntimeError::ArtifactWrite)?;
        if ContentHash::sha256(&existing) == ContentHash::sha256(bytes) {
            return Ok(());
        }
        return Err(RuntimeError::ArtifactWrite);
    }
    let temporary = parent.join(format!(".{}.tmp", RunId::new()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)
            .map_err(|_| RuntimeError::ArtifactWrite)?;
        file.write_all(bytes)
            .map_err(|_| RuntimeError::ArtifactWrite)?;
        file.sync_all().map_err(|_| RuntimeError::ArtifactWrite)?;
        drop(file);
        fs::rename(&temporary, final_path).map_err(|_| RuntimeError::ArtifactWrite)?;
        File::open(parent)
            .and_then(|directory| directory.sync_all())
            .map_err(|_| RuntimeError::ArtifactWrite)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::stream;
    use hull_core::{ContentHash, ProjectRelativePath, Scope};
    use hull_providers::{
        CapabilityAvailability, ProviderFuture, ProviderId, RouteCapabilities, RouteId,
    };
    use std::{
        collections::BTreeSet,
        sync::{Arc, atomic::AtomicUsize},
    };
    use tokio::sync::Notify;

    struct ScriptedProvider {
        calls: Option<Arc<AtomicUsize>>,
    }

    impl Provider for ScriptedProvider {
        fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
            [Capability::Streaming].into_iter().collect()
        }

        fn stream(
            &self,
            _request: ProviderRequest,
            _cancellation: CancellationToken,
        ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
            let calls = self.calls.clone();
            Box::pin(async move {
                if let Some(calls) = calls {
                    calls.fetch_add(1, Ordering::SeqCst);
                }
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta("durable ".to_owned())),
                    Ok(ProviderEvent::TextDelta("answer".to_owned())),
                    Ok(ProviderEvent::Usage(TokenUsage {
                        input: 4,
                        output: 2,
                        cache_read: 0,
                        cache_write: 0,
                    })),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            })
        }
    }

    struct HangingProvider {
        started: Arc<Notify>,
    }

    impl Provider for HangingProvider {
        fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
            [Capability::Streaming].into_iter().collect()
        }

        fn stream(
            &self,
            _request: ProviderRequest,
            _cancellation: CancellationToken,
        ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
            let started = self.started.clone();
            Box::pin(async move {
                started.notify_one();
                Ok(
                    Box::pin(stream::pending::<Result<ProviderEvent, ProviderError>>())
                        as ProviderStream,
                )
            })
        }
    }

    struct FailingProvider;

    impl Provider for FailingProvider {
        fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
            [Capability::Streaming].into_iter().collect()
        }

        fn stream(
            &self,
            _request: ProviderRequest,
            _cancellation: CancellationToken,
        ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
            Box::pin(async {
                Ok(Box::pin(stream::iter(vec![Err(ProviderError::Transient)])) as ProviderStream)
            })
        }
    }

    struct IncompleteProvider;

    impl Provider for IncompleteProvider {
        fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
            [Capability::Streaming].into_iter().collect()
        }

        fn stream(
            &self,
            _request: ProviderRequest,
            _cancellation: CancellationToken,
        ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
            Box::pin(async {
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::Usage(TokenUsage {
                        input: 7,
                        output: 3,
                        cache_read: 0,
                        cache_write: 0,
                    })),
                    Ok(ProviderEvent::Incomplete),
                ])) as ProviderStream)
            })
        }
    }

    struct GatedProvider {
        started: Arc<Notify>,
        release: Arc<Notify>,
    }

    impl Provider for GatedProvider {
        fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
            [Capability::Streaming].into_iter().collect()
        }

        fn stream(
            &self,
            _request: ProviderRequest,
            _cancellation: CancellationToken,
        ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
            let started = self.started.clone();
            let release = self.release.clone();
            Box::pin(async move {
                started.notify_one();
                let events = stream::once(async move {
                    release.notified().await;
                    Ok(ProviderEvent::Completed)
                });
                Ok(Box::pin(events) as ProviderStream)
            })
        }
    }

    fn test_runtime(root: &Path) -> Runtime {
        test_runtime_with(root, Arc::new(ScriptedProvider { calls: None }))
    }

    fn test_runtime_with(root: &Path, adapter: Arc<dyn Provider>) -> Runtime {
        let store = Store::open(root.join("store.sqlite")).unwrap();
        let route_id = RouteId::from("scripted-route");
        let provider_id = ProviderId::from("scripted");
        let route = Route::new(
            route_id,
            provider_id.clone(),
            "https://example.invalid",
            "test-model",
            None,
            RouteCapabilities {
                required: BTreeSet::from([Capability::Streaming]).into(),
                available: BTreeSet::from([Capability::Streaming]).into(),
            },
            [DisclosureCategory::Project].into_iter().collect(),
        );
        Runtime::new(
            store,
            root.join("artifacts"),
            vec![route],
            vec![ProviderRegistration {
                id: provider_id,
                name: "scripted".to_owned(),
                adapter,
            }],
        )
        .unwrap()
    }

    async fn create_project_and_task(
        runtime: &Runtime,
        project: ProjectId,
        seat: SeatId,
        task: TaskId,
    ) {
        runtime
            .submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "fixture".into(),
            })
            .await
            .unwrap();
        runtime
            .submit(RuntimeCommand::CreateTask {
                command_id: CommandId::new(),
                project,
                task,
                title: "generate".into(),
                queue_item: QueueItemId::new(),
                owner: seat,
            })
            .await
            .unwrap();
    }

    #[allow(clippy::too_many_arguments)]
    fn generate_command(
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        scope: Scope,
        owner: SeatId,
        message_id: MessageId,
        message: &str,
        max_output_tokens: Option<u32>,
    ) -> RuntimeCommand {
        RuntimeCommand::Generate {
            command_id,
            run,
            attempt,
            task,
            scope,
            owner,
            route: RouteId::from("scripted-route"),
            route_source: SourceRevision::new(
                ProjectRelativePath::new("route.toml").unwrap(),
                ContentHash::sha256(b"route"),
            ),
            messages: vec![Message::new(
                message_id,
                Role::User,
                vec![ContentBlock::Text {
                    text: message.to_owned(),
                }],
            )],
            max_output_tokens,
        }
    }

    fn assert_cancelled_event_order(
        events: &[hull_core::EventEnvelope],
        run: RunId,
        attempt: AttemptId,
    ) {
        let run_cancel_index = events
            .iter()
            .position(|event| {
                matches!(
                    event.event,
                    hull_core::DomainEvent::RunTransitioned {
                        run: event_run,
                        state: RunState::Cancelled,
                        ..
                    } if event_run == run
                )
            })
            .expect("atomic cancellation records a cancelled run");
        let attempt_cancel_index = events
            .iter()
            .position(|event| {
                matches!(
                    event.event,
                    hull_core::DomainEvent::AttemptTransitioned {
                        run: event_run,
                        attempt: event_attempt,
                        state: AttemptState::Cancelled,
                    } if event_run == run && event_attempt == attempt
                )
            })
            .expect("atomic cancellation records its active attempt");
        let usage_index = events
            .iter()
            .position(|event| {
                matches!(
                    event.event,
                    hull_core::DomainEvent::UsageRecorded { ref usage, .. }
                        if usage.run == run && usage.status == UsageStatus::Unknown
                )
            })
            .expect("cancelled generation records unknown usage");
        assert!(run_cancel_index < attempt_cancel_index);
        assert!(attempt_cancel_index < usage_index);
        assert!(!events.iter().any(|event| matches!(
            event.event,
            hull_core::DomainEvent::TranscriptCommitted { run: event_run, .. } if event_run == run
        )));
    }

    #[tokio::test]
    async fn public_facade_persists_generation_usage_and_transcript_and_replays_cursor() {
        let root = tempfile::tempdir().unwrap();
        let runtime = test_runtime(root.path());
        let mut output = runtime.subscribe_provisional();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        create_project_and_task(&runtime, project, seat, task).await;
        let scope = Scope::new(project, None, None).unwrap();
        let source = SourceRevision::new(
            ProjectRelativePath::new("route.toml").unwrap(),
            ContentHash::sha256(b"route"),
        );
        let first = runtime
            .submit(RuntimeCommand::Generate {
                command_id: CommandId::new(),
                run: RunId::new(),
                attempt: AttemptId::new(),
                task,
                scope,
                owner: seat,
                route: RouteId::from("scripted-route"),
                route_source: source,
                messages: vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "question".into(),
                    }],
                )],
                max_output_tokens: Some(32),
            })
            .await
            .unwrap();
        assert!(first.last_cursor.is_some());
        let mut provisional = Vec::new();
        while let Ok(item) = output.try_recv() {
            provisional.push(item);
        }
        assert_eq!(
            provisional
                .iter()
                .map(|event| event.text.as_str())
                .collect::<String>(),
            "durable answer"
        );
        let snapshot = runtime.snapshot(project).await.unwrap();
        assert_eq!(snapshot.tasks.len(), 1);
        let events = runtime
            .events_after(project, EventCursor::ZERO)
            .await
            .unwrap();
        assert!(events.events.iter().any(|event| matches!(
            event.event,
            hull_core::DomainEvent::RunTransitioned {
                state: RunState::Completed,
                ..
            }
        )));
        assert!(
            events
                .events
                .iter()
                .any(|event| matches!(event.event, hull_core::DomainEvent::UsageRecorded { .. }))
        );
        assert_eq!(first.first_cursor, first.last_cursor);
        assert!(first.last_cursor.unwrap() < events.next_cursor);
        let after_last = runtime
            .events_after(project, events.next_cursor)
            .await
            .unwrap();
        assert_eq!(after_last.events.len(), 0);
        assert_eq!(after_last.next_cursor, events.next_cursor);
        let report = runtime.shutdown(ShutdownMode::Drain).await.unwrap();
        assert_eq!(report.still_running, 0);
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn public_generate_replay_returns_original_receipt_without_lease_leak() {
        let root = tempfile::tempdir().unwrap();
        let provider_calls = Arc::new(AtomicUsize::new(0));
        let runtime = test_runtime_with(
            root.path(),
            Arc::new(ScriptedProvider {
                calls: Some(provider_calls.clone()),
            }),
        );
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let run = RunId::new();
        let attempt = AttemptId::new();
        let command_id = CommandId::new();
        let message_id = MessageId::new();
        let scope = Scope::new(project, None, None).unwrap();
        create_project_and_task(&runtime, project, seat, task).await;

        let first = runtime
            .submit(generate_command(
                command_id,
                run,
                attempt,
                task,
                scope.clone(),
                seat,
                message_id,
                "same request",
                Some(32),
            ))
            .await
            .unwrap();
        let cursor_after_first = runtime.snapshot(project).await.unwrap().cursor;
        assert_eq!(provider_calls.load(Ordering::SeqCst), 1);
        drop(runtime);

        // Reopening the same SQLite database proves replay state is durable, not an in-memory cache.
        let runtime = Runtime::new(
            Store::open(root.path().join("store.sqlite")).unwrap(),
            root.path().join("artifacts"),
            vec![],
            vec![],
        )
        .unwrap();
        let replay = runtime
            .submit(generate_command(
                command_id,
                run,
                attempt,
                task,
                scope.clone(),
                seat,
                message_id,
                "same request",
                Some(32),
            ))
            .await
            .unwrap();
        assert_eq!(replay, first);
        assert_eq!(
            runtime.snapshot(project).await.unwrap().cursor,
            cursor_after_first
        );
        assert_eq!(provider_calls.load(Ordering::SeqCst), 1);

        let changed_payload = runtime
            .submit(generate_command(
                command_id,
                run,
                attempt,
                task,
                scope.clone(),
                seat,
                message_id,
                "changed request",
                Some(32),
            ))
            .await;
        assert!(matches!(
            changed_payload,
            Err(RuntimeError::Store(StoreError::CommandPayloadConflict))
        ));
        assert_eq!(
            runtime.snapshot(project).await.unwrap().cursor,
            cursor_after_first
        );
        assert_eq!(provider_calls.load(Ordering::SeqCst), 1);

        let changed_limit = runtime
            .submit(generate_command(
                command_id,
                run,
                attempt,
                task,
                scope.clone(),
                seat,
                message_id,
                "same request",
                Some(33),
            ))
            .await;
        assert!(matches!(
            changed_limit,
            Err(RuntimeError::Store(StoreError::CommandPayloadConflict))
        ));
        assert_eq!(
            runtime.snapshot(project).await.unwrap().cursor,
            cursor_after_first
        );
        assert_eq!(provider_calls.load(Ordering::SeqCst), 1);

        drop(runtime);
        let runtime = test_runtime_with(
            root.path(),
            Arc::new(ScriptedProvider {
                calls: Some(provider_calls.clone()),
            }),
        );
        let next = runtime
            .submit(generate_command(
                CommandId::new(),
                RunId::new(),
                AttemptId::new(),
                task,
                scope,
                seat,
                MessageId::new(),
                "next request",
                Some(32),
            ))
            .await;
        assert!(next.is_ok(), "subsequent run failed after replay: {next:?}");
        assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn public_cancel_persists_cancelled_run_and_unknown_usage() {
        let root = tempfile::tempdir().unwrap();
        let started = Arc::new(Notify::new());
        let runtime = test_runtime_with(
            root.path(),
            Arc::new(HangingProvider {
                started: started.clone(),
            }),
        );
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let run = RunId::new();
        let attempt = AttemptId::new();
        create_project_and_task(&runtime, project, seat, task).await;
        let generation = {
            let runtime = runtime.clone();
            tokio::spawn(async move {
                runtime
                    .submit(RuntimeCommand::Generate {
                        command_id: CommandId::new(),
                        run,
                        attempt,
                        task,
                        scope: Scope::new(project, None, None).unwrap(),
                        owner: seat,
                        route: RouteId::from("scripted-route"),
                        route_source: SourceRevision::new(
                            ProjectRelativePath::new("route.toml").unwrap(),
                            ContentHash::sha256(b"route"),
                        ),
                        messages: Vec::new(),
                        max_output_tokens: Some(16),
                    })
                    .await
            })
        };
        started.notified().await;
        runtime
            .submit(RuntimeCommand::Cancel {
                command_id: CommandId::new(),
                run,
            })
            .await
            .unwrap();
        let generation_result = generation.await.unwrap();
        assert!(
            matches!(
                generation_result,
                Err(RuntimeError::Provider(ProviderError::Cancelled))
            ),
            "generation result: {generation_result:?}"
        );
        let events = runtime
            .events_after(project, EventCursor::ZERO)
            .await
            .unwrap();
        assert_cancelled_event_order(&events.events, run, attempt);
        assert_eq!(
            runtime
                .shutdown(ShutdownMode::Drain)
                .await
                .unwrap()
                .still_running,
            0
        );
    }

    #[tokio::test]
    async fn provider_failure_is_persisted_without_a_transcript() {
        let root = tempfile::tempdir().unwrap();
        let runtime = test_runtime_with(root.path(), Arc::new(FailingProvider));
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let run = RunId::new();
        create_project_and_task(&runtime, project, seat, task).await;
        let result = runtime
            .submit(RuntimeCommand::Generate {
                command_id: CommandId::new(),
                run,
                attempt: AttemptId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                owner: seat,
                route: RouteId::from("scripted-route"),
                route_source: SourceRevision::new(
                    ProjectRelativePath::new("route.toml").unwrap(),
                    ContentHash::sha256(b"route"),
                ),
                messages: Vec::new(),
                max_output_tokens: Some(16),
            })
            .await;
        assert!(matches!(
            result,
            Err(RuntimeError::Provider(ProviderError::Transient))
        ));
        let events = runtime
            .events_after(project, EventCursor::ZERO)
            .await
            .unwrap();
        assert!(events.events.iter().any(|event| matches!(
            event.event,
            hull_core::DomainEvent::RunTransitioned {
                run: event_run,
                state: RunState::Failed,
                ..
            } if event_run == run
        )));
        assert!(events.events.iter().any(|event| matches!(
            event.event,
            hull_core::DomainEvent::UsageRecorded { ref usage, .. }
                if usage.run == run && usage.status == UsageStatus::Unknown
        )));
        assert!(!events.events.iter().any(|event| matches!(
            event.event,
            hull_core::DomainEvent::TranscriptCommitted { run: event_run, .. } if event_run == run
        )));
    }

    #[tokio::test]
    async fn incomplete_provider_event_preserves_reported_usage_without_transcript() {
        let root = tempfile::tempdir().unwrap();
        let runtime = test_runtime_with(root.path(), Arc::new(IncompleteProvider));
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let run = RunId::new();
        create_project_and_task(&runtime, project, seat, task).await;
        let result = runtime
            .submit(RuntimeCommand::Generate {
                command_id: CommandId::new(),
                run,
                attempt: AttemptId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                owner: seat,
                route: RouteId::from("scripted-route"),
                route_source: SourceRevision::new(
                    ProjectRelativePath::new("route.toml").unwrap(),
                    ContentHash::sha256(b"route"),
                ),
                messages: Vec::new(),
                max_output_tokens: Some(16),
            })
            .await;
        assert!(matches!(
            result,
            Err(RuntimeError::Provider(ProviderError::Protocol))
        ));
        let events = runtime
            .events_after(project, EventCursor::ZERO)
            .await
            .unwrap();
        assert!(events.events.iter().any(|event| matches!(
            event.event,
            hull_core::DomainEvent::RunTransitioned {
                run: event_run,
                state: RunState::Failed,
                ..
            } if event_run == run
        )));
        assert!(events.events.iter().any(|event| matches!(
            event.event,
            hull_core::DomainEvent::UsageRecorded { ref usage, .. }
                if usage.run == run
                    && usage.status == UsageStatus::ProviderReported
                    && usage.tokens.is_some_and(|tokens| {
                        tokens.input == 7 && tokens.output == 3
                    })
        )));
        assert!(!events.events.iter().any(|event| matches!(
            event.event,
            hull_core::DomainEvent::TranscriptCommitted { run: event_run, .. } if event_run == run
        )));
    }

    #[tokio::test]
    async fn unconfigured_route_is_rejected_before_durable_run_creation() {
        let root = tempfile::tempdir().unwrap();
        let runtime = test_runtime(root.path());
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        create_project_and_task(&runtime, project, seat, task).await;
        let before = runtime.snapshot(project).await.unwrap().cursor;
        let result = runtime
            .submit(RuntimeCommand::Generate {
                command_id: CommandId::new(),
                run: RunId::new(),
                attempt: AttemptId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                owner: seat,
                route: RouteId::from("not-configured"),
                route_source: SourceRevision::new(
                    ProjectRelativePath::new("route.toml").unwrap(),
                    ContentHash::sha256(b"route"),
                ),
                messages: Vec::new(),
                max_output_tokens: Some(16),
            })
            .await;
        assert!(matches!(result, Err(RuntimeError::UnknownRoute)));
        let after = runtime.snapshot(project).await.unwrap().cursor;
        assert_eq!(after, before);
    }

    #[tokio::test]
    async fn drain_shutdown_waits_for_active_provider_generation() {
        let root = tempfile::tempdir().unwrap();
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let runtime = test_runtime_with(
            root.path(),
            Arc::new(GatedProvider {
                started: started.clone(),
                release: release.clone(),
            }),
        );
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        create_project_and_task(&runtime, project, seat, task).await;
        let generation = {
            let runtime = runtime.clone();
            tokio::spawn(async move {
                runtime
                    .submit(RuntimeCommand::Generate {
                        command_id: CommandId::new(),
                        run: RunId::new(),
                        attempt: AttemptId::new(),
                        task,
                        scope: Scope::new(project, None, None).unwrap(),
                        owner: seat,
                        route: RouteId::from("scripted-route"),
                        route_source: SourceRevision::new(
                            ProjectRelativePath::new("route.toml").unwrap(),
                            ContentHash::sha256(b"route"),
                        ),
                        messages: Vec::new(),
                        max_output_tokens: Some(16),
                    })
                    .await
            })
        };
        started.notified().await;
        let shutdown = {
            let runtime = runtime.clone();
            tokio::spawn(async move { runtime.shutdown(ShutdownMode::Drain).await })
        };
        tokio::task::yield_now().await;
        assert!(!shutdown.is_finished());
        release.notify_one();
        assert!(generation.await.unwrap().is_ok());
        let report = shutdown.await.unwrap().unwrap();
        assert_eq!(report.still_running, 0);
    }
}
