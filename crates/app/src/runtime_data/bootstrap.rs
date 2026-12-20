mod away;
mod compact;
mod decisions;
pub(crate) mod instructions;
mod model_routes;
mod triage;
pub(crate) use model_routes::RuntimeModelData;
mod portable_project;
mod project_home;
mod provider_connection;
mod provider_route_management;
pub(crate) mod routines;
mod runtime_host;
mod seat_message;
mod seat_stream;
#[cfg(test)]
pub(crate) mod test_support;
pub(crate) mod todo;
mod transcript;
pub(crate) use transcript::TranscriptFragmentAssembly;
pub(crate) mod user_model;
pub(crate) use decisions::{AnswerSubmissionError, InboxQuery};
use hull_core::CreateWorkInput;
use hull_core::ProjectListPage;
use hull_core::{
    AttemptId, Message, MessageId, ProjectId, Role, RunId, RunState, Scope, SeatId,
    SeatView as RuntimeSeatView, TaskId,
};
#[cfg(test)]
use hull_runtime::MAX_ACTIVE_READS;
use hull_runtime::ProjectRuntimeContexts;
#[cfg(test)]
use hull_runtime::ReadAdmission;
use hull_runtime::{
    GitFileChange, GitFileDiff, HostProviderRouteSettings, ProvisionalOutput, Runtime,
    RuntimeError, open_project_free_host_runtime,
};
pub(crate) use hull_runtime::{ProjectRecoveryIssue, ProjectRootRecoveryOutcome};
use hull_runtime::{ReadExecutionError, ReadGuard, ReadTracker};
pub(crate) use portable_project::PortableProjectFolderOutcome;
pub(crate) use project_home::ProjectHomeLoadOutcome;
pub use runtime_host::RuntimeHost;
pub(crate) use runtime_host::{HostStartupError, HostStartupIssue};
use std::{
    future::Future,
    path::PathBuf,
    sync::{Arc, mpsc},
};
use tokio::{runtime::Handle, sync::oneshot, task::JoinError};

pub const PROJECT_SEAT_LIMIT: usize = 500;

#[derive(Clone)]
pub(crate) struct WorkStartPlan {
    pub create: CreateWorkInput,
    pub explicit_seat: Option<SeatId>,
    pub run: RunId,
}

pub(crate) enum RunProvisionalReceiver {
    Snapshot(tokio::sync::mpsc::Receiver<()>),
    PerRun(tokio::sync::mpsc::Receiver<ProvisionalOutput>),
}

pub(crate) enum RunProvisionalEvent {
    Snapshot,
    Delta(ProvisionalOutput),
}

impl RunProvisionalReceiver {
    pub(crate) fn is_per_run(&self) -> bool {
        matches!(self, Self::PerRun(_))
    }

    pub(crate) async fn recv(&mut self) -> Option<RunProvisionalEvent> {
        match self {
            Self::Snapshot(receiver) => receiver
                .recv()
                .await
                .map(|()| RunProvisionalEvent::Snapshot),
            Self::PerRun(receiver) => receiver.recv().await.map(RunProvisionalEvent::Delta),
        }
    }

    pub(crate) fn try_recv(
        &mut self,
    ) -> Result<RunProvisionalEvent, tokio::sync::mpsc::error::TryRecvError> {
        match self {
            Self::Snapshot(receiver) => receiver.try_recv().map(|()| RunProvisionalEvent::Snapshot),
            Self::PerRun(receiver) => receiver.try_recv().map(RunProvisionalEvent::Delta),
        }
    }
}

pub(crate) struct StartedRun {
    pub project: Option<ProjectId>,
    pub task: Option<TaskId>,
    pub owner: SeatId,
    pub run: RunId,
    pub attempt: AttemptId,
    pub tool_activity: Option<hull_runtime::ToolActivitySubscription>,
    pub provisional: RunProvisionalReceiver,
    pub completion: oneshot::Receiver<Result<RunState, RuntimeError>>,
}

/// A message the user sent while its seat was busy. It waits for the seat's current turn and can be
/// taken back until then.
pub(crate) struct QueuedSeatMessage {
    pub run: RunId,
    /// None when the correction joined the current turn instead of starting its own.
    pub admission: std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Option<StartedRun>, String>> + Send>,
    >,
}

/// A message waiting for its busy seat, as the seat will read it.
pub(crate) struct QueuedMessage {
    pub steering: bool,
    pub run: RunId,
    pub text: String,
    /// Who sent it when it is not the user's own message, which only the user's can be taken back.
    pub sender: Option<String>,
}

/// A message returned to its sender's composer, with the files it cited.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct TakenBackMessage {
    pub text: String,
    pub attachments: Vec<std::sync::Arc<PendingAttachment>>,
    /// The files that could not be loaded again; the text and the other files still come back.
    pub missing_files: Vec<String>,
}

pub(crate) enum SeatMessageResult {
    Started(StartedRun),
    Queued(QueuedSeatMessage),
    Steered,
    Compacted,
    Cleared,
}

#[derive(Clone)]
pub struct RuntimeHostData {
    pub(crate) runtime: Runtime,
    project_contexts: Arc<ProjectRuntimeContexts>,
    executor: Handle,
    tracker: Arc<ReadTracker>,
    shell_capture: runtime_host::ShellEnvironmentCapture,
    route_settings: HostProviderRouteSettings,
    composer_attachments: ComposerAttachments,
}

/// A project selection layered over the one host Runtime and shutdown tracker.
#[derive(Clone)]
pub struct RuntimeProjectData {
    host: RuntimeHostData,
    project: ProjectId,
    project_name: String,
}

impl std::ops::Deref for RuntimeProjectData {
    type Target = RuntimeHostData;

    fn deref(&self) -> &Self::Target {
        &self.host
    }
}

mod composer_attachments;
mod project_load;
mod prompt_commands;
mod provider_routes;
pub(crate) use composer_attachments::{AttachmentContent, ComposerAttachments, PendingAttachment};
pub(crate) use project_load::ProjectCommandError;
pub use project_load::{
    ProjectLoadError, ProjectLoadOutcome, ProjectSelection, ProjectSelectionEpoch,
};
use prompt_commands::{message_blocks, user_message};

impl RuntimeProjectData {
    pub fn project(&self) -> ProjectId {
        self.project
    }

    pub fn host_data(&self) -> RuntimeHostData {
        self.host.clone()
    }

    pub fn project_name(&self) -> &str {
        &self.project_name
    }
}

impl RuntimeHostData {
    pub(crate) async fn resolve_user_file_path(
        &self,
        project: Option<ProjectId>,
        path: PathBuf,
    ) -> Result<PathBuf, String> {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.resolve_user_file_path(project, path).await })
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())
    }

    /// Where a path a seat wrote points: absolute and `~/` paths as they are, anything else
    /// under its saved working directory. Returns the seat's folders when it has a project.
    pub(crate) async fn resolve_seat_path(
        &self,
        origin: Option<(ProjectId, SeatId)>,
        path: PathBuf,
    ) -> (Result<PathBuf, String>, Option<hull_core::ProjectFolders>) {
        let Some(origin) = origin else {
            return (self.resolve_user_file_path(None, path).await, None);
        };
        let runtime = self.runtime.clone();
        let (project, seat) = origin;
        let folders = self
            .executor
            .spawn(async move { runtime.resolved_seat_working_directory(project, seat).await })
            .await
            .map_err(|error| error.to_string())
            .and_then(|result| result.map_err(|error| error.to_string()));
        let result = if path.is_absolute() || path.starts_with("~") {
            self.resolve_user_file_path(None, path).await
        } else {
            match &folders {
                Ok((folders, directory)) => Ok(folders.resolve(directory, &path)),
                Err(error) => Err(error.clone()),
            }
        };
        (result, folders.ok().map(|(folders, _)| folders))
    }

    /// The bytes of a local image a seat named, refused past `max_bytes`.
    pub(crate) async fn seat_image_file(
        &self,
        origin: Option<(ProjectId, SeatId)>,
        path: PathBuf,
        max_bytes: u64,
    ) -> Result<Arc<[u8]>, String> {
        let path = self.resolve_seat_path(origin, path).await.0?;
        self.executor
            .spawn_blocking(move || {
                let metadata = std::fs::metadata(&path)
                    .map_err(|_| format!("Nothing is at {}.", path.display()))?;
                // Devices and pipes report no length and may never end.
                if !metadata.is_file() {
                    return Err(format!("{} is not an image file.", path.display()));
                }
                if metadata.len() > max_bytes {
                    return Err(format!("{} is too large to show.", path.display()));
                }
                // The file can change after the check above, so the read is capped too.
                let unreadable = || format!("{} could not be read.", path.display());
                let mut bytes = Vec::new();
                std::io::Read::read_to_end(
                    &mut std::io::Read::take(
                        std::fs::File::open(&path).map_err(|_| unreadable())?,
                        max_bytes + 1,
                    ),
                    &mut bytes,
                )
                .map_err(|_| unreadable())?;
                if bytes.len() as u64 > max_bytes {
                    return Err(format!("{} is too large to show.", path.display()));
                }
                Ok(Arc::from(bytes))
            })
            .await
            .map_err(|_| "Hull stopped before the image could be read.".to_owned())?
    }

    pub(crate) async fn seat_folders(
        &self,
        (project, seat): (ProjectId, SeatId),
    ) -> Result<hull_core::ProjectFolders, String> {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                runtime
                    .seat_folders(project, seat)
                    .await
                    .map(|(folders, _)| folders)
            })
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())
    }

    pub(crate) async fn seat_pull_request(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> hull_runtime::PullRequestLookup {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.seat_pull_request(project, seat).await })
            .await
            .unwrap_or_else(|_| {
                hull_runtime::PullRequestLookup::Unavailable("The GitHub lookup failed.".into())
            })
    }

    pub(crate) async fn remove_project_folder(
        &self,
        project: ProjectId,
        name: String,
    ) -> Result<(), String> {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.remove_project_folder(project, name).await })
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())
    }

    /// Waits for the bounded login-shell capture before a user-requested Terminal launch, and
    /// returns the login shell's variables, which a Terminal starts with like an agent's shell does.
    pub(crate) async fn terminal_environment_after_capture(
        &self,
    ) -> Result<std::collections::HashMap<String, String>, String> {
        let state = &self.shell_capture.state;
        if !state.capture_pending() && state.current().is_none() {
            self.shell_capture.start(&self.executor, &self.runtime);
        }
        let environment = state
            .wait_for_capture(&tokio_util::sync::CancellationToken::new())
            .await
            .ok_or(
                "your login shell environment is unavailable. Repair it, then retry opening Terminal.",
            )?;
        Ok(environment
            .values()
            .iter()
            .filter_map(|(key, value)| Some((key.to_str()?.to_owned(), value.to_str()?.to_owned())))
            .collect())
    }

    /// Retries the login-shell capture after the user repaired the shell configuration.
    pub(crate) fn retry_shell_environment(&self) {
        self.shell_capture.start(&self.executor, &self.runtime);
    }

    pub(crate) async fn seat_working_directory(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<PathBuf, String> {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.seat_working_directory(project, seat).await })
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())
    }

    pub(crate) async fn composer_draft(
        &self,
        seat: SeatId,
    ) -> Result<Option<hull_store::ComposerDraft>, String> {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.composer_draft(seat).await })
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())
    }

    pub(crate) async fn save_composer_draft(
        &self,
        seat: SeatId,
        draft: hull_store::ComposerDraft,
    ) -> Result<(), String> {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.save_composer_draft(seat, draft).await })
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())
    }

    pub(crate) async fn clear_composer_draft_if_matches(
        &self,
        seat: SeatId,
        expected: hull_store::ComposerDraft,
    ) -> Result<bool, String> {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                runtime
                    .clear_composer_draft_if_matches(seat, expected)
                    .await
            })
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())
    }

    pub(crate) async fn composer_draft_legacy_imported(
        &self,
        seat: SeatId,
    ) -> Result<bool, String> {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.composer_draft_legacy_imported(seat).await })
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())
    }

    pub(crate) async fn import_legacy_composer_draft(
        &self,
        seat: SeatId,
        draft: hull_store::ComposerDraft,
    ) -> Result<bool, String> {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.import_legacy_composer_draft(seat, draft).await })
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())
    }

    pub(crate) async fn list_user_directory(
        &self,
        project: Option<ProjectId>,
        path: PathBuf,
    ) -> Result<Vec<(PathBuf, bool)>, String> {
        let path = self.resolve_user_file_path(project, path).await?;
        validate_viewer_path(&path)?;
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.list_user_directory(None, path).await })
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())
    }

    pub(crate) async fn git_file_changes(
        &self,
        root: PathBuf,
    ) -> Result<Vec<GitFileChange>, String> {
        let root = self.resolve_user_file_path(None, root).await?;
        validate_viewer_path(&root)?;
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.git_file_changes(root).await })
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())
    }

    pub(crate) async fn git_file_diff(
        &self,
        root: PathBuf,
        path: PathBuf,
    ) -> Result<Option<GitFileDiff>, String> {
        let root = self.resolve_user_file_path(None, root).await?;
        validate_viewer_path(&path)?;
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.git_file_diff(root, path).await })
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())
    }

    pub(crate) async fn read_user_confirmed_file(&self, path: PathBuf) -> Result<Vec<u8>, String> {
        #[cfg(feature = "offscreen-capture")]
        if std::env::var("HULL_OFFSCREEN_SCENARIO").is_ok()
            && std::env::var("HULL_CAPTURE_VIEWER").as_deref() == Ok("loading")
            && path
                .file_name()
                .is_some_and(|name| name == "viewer-preview.md")
            && self.project_contexts.data_dir().is_some_and(|root| {
                crate::offscreen_capture::is_marked_scratch(root)
                    && path
                        .parent()
                        .and_then(|parent| parent.canonicalize().ok())
                        .zip(root.canonicalize().ok())
                        .is_some_and(|(parent, root)| parent == root)
            })
        {
            std::future::pending::<()>().await;
        }
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.read_user_confirmed_file(None, path).await })
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())
    }

    pub(crate) async fn read_user_confirmed_file_page(
        &self,
        path: PathBuf,
        offset: u64,
    ) -> Result<hull_runtime::UserConfirmedFilePage, String> {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                runtime
                    .read_user_confirmed_file_page(None, path, offset)
                    .await
            })
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())
    }

    pub(crate) async fn read_user_confirmed_file_page_at_line(
        &self,
        path: PathBuf,
        first_line: usize,
    ) -> Result<hull_runtime::UserConfirmedFilePage, String> {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                runtime
                    .read_user_confirmed_file_page_at_line(None, path, first_line)
                    .await
            })
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())
    }

    pub(crate) async fn user_confirmed_file_identity(
        &self,
        path: PathBuf,
    ) -> Result<hull_runtime::UserConfirmedFileIdentity, String> {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.user_confirmed_file_identity(None, path).await })
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())
    }

    pub(crate) fn same_host(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.project_contexts, &other.project_contexts)
    }

    pub(crate) async fn builtin_tools(&self) -> Result<Vec<hull_runtime::BuiltinTool>, String> {
        #[cfg(feature = "offscreen-capture")]
        {
            let mode = std::env::var("HULL_CAPTURE_TOOLS_CATALOG_ERROR");
            if std::env::var("HULL_OFFSCREEN_SCENARIO").is_ok()
                && matches!(mode.as_deref(), Ok("1" | "hold"))
                && let Some(root) = self
                    .data_dir()
                    .filter(|path| crate::offscreen_capture::is_marked_scratch(path))
            {
                if mode.as_deref() == Ok("hold") {
                    let marker = root.join(".hull-tools-catalog-failed");
                    if marker.exists() {
                        std::future::pending::<()>().await;
                    }
                    std::fs::write(marker, "").map_err(|error| error.to_string())?;
                }
                return Err("Could not read built-in tools: scratch catalog fault".to_owned());
            }
        }
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.builtin_tools().await })
            .await
            .map_err(|error| format!("Could not read built-in tools: {error}"))?
            .map_err(|error| format!("Could not read built-in tools: {error}"))
    }

    pub(crate) async fn project_hooks(
        &self,
        project: ProjectId,
    ) -> Result<hull_runtime::ProjectHooks, String> {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.project_hooks(project).await })
            .await
            .map_err(|error| format!("Couldn’t read hooks: {error}"))?
            .map_err(|error| format!("Couldn’t read hooks: {error}"))
    }

    pub(crate) fn hull_seat_id(&self) -> SeatId {
        self.runtime.hull_seat_id()
    }

    /// The home folder from the login shell, where save and open panels start.
    pub(crate) fn user_root(&self) -> Option<PathBuf> {
        self.shell_capture.state.user_root()
    }

    pub(crate) fn data_dir(&self) -> Option<&std::path::Path> {
        self.project_contexts.data_dir()
    }

    pub(crate) fn composer_attachments(&self) -> &ComposerAttachments {
        &self.composer_attachments
    }

    pub(crate) fn executor(&self) -> Handle {
        self.executor.clone()
    }
}

impl RuntimeHostData {
    async fn run_tracked_read<T, F>(&self, future: F) -> Result<T, ProjectLoadError>
    where
        T: Send + 'static,
        F: Future<Output = Result<T, RuntimeError>> + Send + 'static,
    {
        self.tracker
            .run_read(&self.executor, future)
            .await
            .map_err(ProjectLoadError::from)?
            .map_err(ProjectLoadError::from)
    }

    pub(crate) async fn run_on_executor<T, F>(&self, future: F) -> Result<T, ProjectLoadError>
    where
        T: Send + 'static,
        F: Future<Output = Result<T, ProjectLoadError>> + Send + 'static,
    {
        self.tracker
            .run_operation(&self.executor, future)
            .await
            .map_err(ProjectLoadError::from)?
    }
}

impl RuntimeProjectData {
    pub(crate) async fn send_seat_message(
        &self,
        seat: RuntimeSeatView,
        text: String,
        run: RunId,
        attachments: Vec<hull_core::ContentBlock>,
        steer_busy: bool,
    ) -> Result<SeatMessageResult, String> {
        let has_attachments = !attachments.is_empty();
        let expanded = if text.trim_start().starts_with('/') {
            let registry = self.discover_commands().await?;
            let original = text.clone();
            let result = self
                .executor
                .spawn_blocking(move || registry.expand_for_chat(&original, has_attachments))
                .await
                .map_err(|_| {
                    "Commands could not be loaded. Reopen Hull and try again.".to_owned()
                })?;
            match result {
                Ok(command) => command,
                Err(error @ hull_runtime::commands::CommandError::BuiltInWithAttachments) => return Err(error.to_string()),
                Err(hull_runtime::commands::CommandError::InvalidArguments) => {
                    return Err("Command arguments could not be read. Check the quoting and required arguments.".to_owned());
                }
                Err(_) => return Err("The command could not be loaded. Check its file and any referenced project files, then try again.".to_owned()),
            }
        } else {
            None
        };
        let message = if let Some(expanded) = expanded {
            expanded.into_message(MessageId::new(), attachments)
        } else {
            let mut blocks = if text.trim().is_empty() && !attachments.is_empty() {
                Vec::new()
            } else {
                message_blocks(None, text.trim().to_owned())
            };
            blocks.extend(attachments);
            Message::new(MessageId::new(), Role::User, blocks)
        };
        self.send_seat_message_with_instruction_inner(seat, text, message, run, steer_busy)
            .await
    }

    /// Sends a message to the project's lead, preparing a lead for a project that has none.
    pub(crate) async fn send_to_lead(
        &self,
        text: String,
        run: RunId,
        attachments: Vec<hull_core::ContentBlock>,
        steer_busy: bool,
    ) -> Result<SeatMessageResult, String> {
        let (lead, _) = self.current_lead(None, None).await?;
        self.send_seat_message(lead, text, run, attachments, steer_busy)
            .await
    }

    pub(crate) async fn send_routine_intent_to_lead_with_busy_delivery(
        &self,
        text: String,
        requested_seat: Option<SeatId>,
        expected_lead: Option<SeatId>,
        run: RunId,
        attachments: Vec<hull_core::ContentBlock>,
        steer_busy: bool,
    ) -> Result<(SeatId, SeatMessageResult), String> {
        let (seat, requested_seat) = self.current_lead(requested_seat, expected_lead).await?;
        let lead = seat.seat;
        let instruction = routine_target_guidance(requested_seat);
        let display_text = format!("Schedule request: {}", text.trim());
        let message = user_message(
            Some(instruction),
            text.trim().to_owned(),
            Some(display_text),
            attachments,
        );
        let result = self
            .send_seat_message_with_instruction_inner(seat, text, message, run, steer_busy)
            .await?;
        Ok((lead, result))
    }

    /// Sends `text` to the seat that delivered `follow_up`, with that result as context.
    pub(crate) async fn send_follow_up_with_busy_delivery(
        &self,
        seat: RuntimeSeatView,
        text: String,
        follow_up: &crate::seat_view::ResultFollowUp,
        run: RunId,
        attachments: Vec<hull_core::ContentBlock>,
        steer_busy: bool,
    ) -> Result<SeatMessageResult, String> {
        let display_text = format!("Follow-up on {}: {}", follow_up.title, text.trim());
        let message = user_message(
            Some(follow_up.instruction()),
            text.trim().to_owned(),
            Some(display_text),
            attachments,
        );
        self.send_seat_message_with_instruction_inner(seat, text, message, run, steer_busy)
            .await
    }

    /// The project's designated lead, and the requested seat's ID and name when one was asked for.
    async fn current_lead(
        &self,
        requested_seat: Option<SeatId>,
        expected_lead: Option<SeatId>,
    ) -> Result<(RuntimeSeatView, Option<(SeatId, String)>), String> {
        let project = self.project;
        self.project_runtime_context(project).await?;
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.ensure_default_project_lead(project).await })
            .await
            .map_err(|_| "Hull stopped before the project lead could be prepared.".to_owned())?
            .map_err(|_| {
                "The project lead could not be prepared. Keep this draft and retry.".to_owned()
            })?;
        let runtime = self.runtime.clone();
        let designation = self
            .executor
            .spawn(async move { runtime.project_lead_designation(project).await })
            .await
            .map_err(|_| "Hull stopped before the project lead could be found.".to_owned())?
            .map_err(|_| {
                "The project's lead could not be loaded. Keep this draft and retry.".to_owned()
            })?;
        let Some(lead) = designation
            .seat
            .filter(|_| designation.state == hull_core::ProjectLeadState::Designated)
        else {
            return Err(
                "This project has no available lead. Keep this draft and retry later.".into(),
            );
        };
        let runtime = self.runtime.clone();
        let snapshot = self
            .executor
            .spawn(async move {
                runtime
                    .seat_view_snapshot(project, PROJECT_SEAT_LIMIT)
                    .await
            })
            .await
            .map_err(|_| "Hull stopped before the project lead could be loaded.".to_owned())?
            .map_err(|_| {
                "The project lead could not be loaded. Keep this draft and retry.".to_owned()
            })?;
        if !matches!(snapshot.availability, Ok(())) {
            return Err("Project seats could not be confirmed. Keep this draft and retry.".into());
        }
        let requested_seat = requested_seat
            .map(|requested| {
                snapshot
                    .seats
                    .iter()
                    .find(|seat| seat.seat == requested && seat.project == project)
                    .map(|seat| (seat.seat, seat.display_name.clone()))
                    .ok_or_else(|| {
                        "The selected target is no longer available in this project. Keep this draft and choose another target.".to_owned()
                    })
            })
            .transpose()?;
        let seat = snapshot
            .seats
            .into_iter()
            .find(|seat| seat.seat == lead && seat.project == project)
            .ok_or_else(|| {
                "The project lead is not available in this project. Keep this draft and retry."
                    .to_owned()
            })?;
        let runtime = self.runtime.clone();
        let current = self
            .executor
            .spawn(async move { runtime.project_lead_designation(project).await })
            .await
            .map_err(|_| "Hull stopped before the project lead could be checked.".to_owned())?
            .map_err(|_| {
                "The project lead could not be checked. Keep this draft and retry.".to_owned()
            })?;
        if current.state != hull_core::ProjectLeadState::Designated
            || current.seat != Some(lead)
            || expected_lead.is_some_and(|expected| expected != lead)
        {
            return Err(
                "The project lead changed. Keep this draft and open the current lead chat.".into(),
            );
        }
        Ok((seat, requested_seat))
    }

    async fn start_seat_work(
        &self,
        seat: RuntimeSeatView,
        text: String,
        authored_message: Message,
        run: RunId,
    ) -> Result<SeatMessageResult, String> {
        let text = if !text.is_empty() {
            text
        } else if authored_message
            .content()
            .iter()
            .any(|block| matches!(block, hull_core::ContentBlock::Image { .. }))
        {
            "Image attachment".to_owned()
        } else {
            "File attachment".to_owned()
        };
        let task = TaskId::new();
        let scope = Scope::new(self.project, None, None)
            .map_err(|_| "The project scope could not be prepared for this seat.".to_owned())?;
        self.start_work_with_progress(
            WorkStartPlan {
                create: CreateWorkInput {
                    task,
                    scope,
                    title: text
                        .lines()
                        .next()
                        .unwrap_or(&text)
                        .chars()
                        .take(96)
                        .collect(),
                    outcome: text,
                    done_condition: None,
                    owner: seat.seat,
                    input: vec![authored_message],
                },
                explicit_seat: Some(seat.seat),
                run,
            },
            None,
        )
        .await
        .map_err(|error| error.to_string())
        .map(SeatMessageResult::Started)
    }

    async fn project_runtime_context(&self, project: ProjectId) -> Result<(), String> {
        let contexts = self.project_contexts.clone();
        self.executor
            .spawn(async move { contexts.ensure(project).await })
            .await
            .map_err(|_| "Hull stopped before opening the project context.".to_owned())?
    }

    pub(crate) async fn ensure_project_context(&self) -> Result<(), String> {
        let guard = self
            .tracker
            .begin_operation()
            .ok_or_else(|| "Hull stopped before opening the project context.".to_owned())?;
        let contexts = self.project_contexts.clone();
        let project = self.project;
        self.executor
            .spawn(async move {
                let _guard = guard;
                contexts.ensure(project).await
            })
            .await
            .map_err(|_| "Hull stopped before opening the project context.".to_owned())?
    }

    pub async fn load_project(&self, selection: ProjectSelection) -> ProjectLoadOutcome {
        let contexts = self.project_contexts.clone();
        let project = selection.project();
        let result = self
            .run_tracked_read(async move {
                contexts
                    .load_project_seats(project, PROJECT_SEAT_LIMIT)
                    .await
            })
            .await;
        ProjectLoadOutcome { selection, result }
    }
}

impl RuntimeHostData {
    #[must_use]
    pub fn for_project(
        &self,
        project: ProjectId,
        project_name: impl Into<String>,
    ) -> RuntimeProjectData {
        RuntimeProjectData {
            host: self.clone(),
            project,
            project_name: project_name.into(),
        }
    }

    pub async fn load_projects(
        &self,
        offset: usize,
        limit: usize,
    ) -> Result<ProjectListPage, ProjectLoadError> {
        #[cfg(feature = "offscreen-capture")]
        if offset == 0
            && std::env::var("HULL_OFFSCREEN_SCENARIO").is_ok()
            && std::env::var("HULL_CAPTURE_SWITCHER_INITIAL_ERROR").as_deref() == Ok("1")
            && self
                .data_dir()
                .is_some_and(crate::offscreen_capture::is_marked_scratch)
        {
            return Err(ProjectLoadError::Busy);
        }
        let runtime = self.runtime.clone();
        self.run_tracked_read(async move { runtime.list_projects(offset, limit).await })
            .await
    }

    pub async fn submit_project_command<T, F, Fut>(
        &self,
        operation: F,
    ) -> Result<T, ProjectCommandError>
    where
        T: Send + 'static,
        F: FnOnce(Runtime) -> Fut,
        Fut: std::future::Future<Output = Result<T, RuntimeError>> + Send + 'static,
    {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(operation(runtime))
            .await
            .map_err(|_| ProjectCommandError::ExecutorStopped)?
            .map_err(ProjectCommandError::Runtime)
    }
}

impl RuntimeProjectData {
    pub(crate) async fn start_work_with_progress(
        &self,
        plan: WorkStartPlan,
        seat_ready: Option<oneshot::Sender<()>>,
    ) -> Result<StartedRun, String> {
        if plan.create.scope.project() != self.project
            || plan
                .create
                .input
                .iter()
                .all(|message| message.content().is_empty())
        {
            return Err(String::from(
                "The work request is invalid. Review it and try again.",
            ));
        }
        let project = self.project;
        self.project_runtime_context(project).await.map_err(|_| {
            String::from("The project runtime is unavailable. Reopen the project and try again.")
        })?;
        // Reject an unavailable route before any seat or task is created.
        if let Some(seat) = plan.explicit_seat {
            RuntimeModelData::new(self.host_data(), Some(project))
                .resolve_seat_route(seat)
                .await?;
        } else {
            self.resolve_start_route()?;
        }
        let runtime = self.runtime.clone();
        let ensure_seat = hull_runtime::EnsureNativeSeatForStart {
            project,
            candidate_seat: plan.create.owner,
            explicitly_selected_seat: plan.explicit_seat,
        };
        let runtime_for_seat = runtime.clone();
        let seat = execute_work_start_operation(
            &self.executor,
            "A seat could not be prepared for this work. Retry the same request.",
            "Hull stopped before checking project seats. Retry the same request.",
            async move {
                runtime_for_seat
                    .ensure_native_seat_for_start(ensure_seat)
                    .await
            },
        )
        .await?;
        if let Some(seat_ready) = seat_ready {
            // The caller may have stopped waiting for seat admission.
            let _receiver_closed = seat_ready.send(()).is_err();
        }
        let mut dispatch_plan = plan;
        dispatch_plan.create.owner = seat;
        let guard = self
            .tracker
            .begin_operation()
            .ok_or_else(|| String::from("Hull is shutting down. Reopen the project to retry."))?;
        let runtime_for_work = runtime.clone();
        let create = dispatch_plan.create.clone();
        let task = dispatch_plan.create.task;
        let input = execute_work_start_operation(
            &self.executor,
            "The work or its request could not be saved. Retry the same request.",
            "Hull stopped before saving this work.",
            async move {
                runtime_for_work.create_user_requested_work(create).await?;
                runtime_for_work.task_input(project, task).await
            },
        )
        .await?;
        dispatch_plan.create.input = input;
        self.dispatch_start_run(runtime, dispatch_plan, guard).await
    }

    async fn dispatch_start_run(
        &self,
        runtime: Runtime,
        plan: WorkStartPlan,
        guard: ReadGuard,
    ) -> Result<StartedRun, String> {
        let run = plan.run;
        let tool_activity = runtime
            .prepare_tool_activity(run)
            .inspect_err(|_| tracing::warn!("Could not prepare tool activity"))
            .ok();
        let (started_sender, started_receiver) = oneshot::channel();
        let (completion_sender, completion) = oneshot::channel();
        self.executor.spawn(async move {
            let (admitted, run_completion, handle) =
                match prepare_start_work_run(&runtime, plan).await {
                    Ok(delivery) => delivery,
                    Err(message) => {
                        drop(started_sender.send(Err(message)));
                        return;
                    }
                };
            let started = StartedRun {
                project: admitted.project,
                task: admitted.task,
                owner: admitted.owner,
                run: admitted.run,
                attempt: admitted.attempt,
                tool_activity,
                provisional: RunProvisionalReceiver::PerRun(handle),
                completion,
            };
            drop(started_sender.send(Ok(started)));
            drop(guard);
            let result = match run_completion.await {
                Ok(result) => result.map(|()| RunState::Completed),
                Err(_) => Err(RuntimeError::StoreWorkerFailed),
            };
            drop(completion_sender.send(result));
        });
        started_receiver
            .await
            .map_err(|_| String::from("Hull stopped before the run could be confirmed."))?
    }
}

async fn prepare_start_work_run(
    runtime: &Runtime,
    plan: WorkStartPlan,
) -> Result<
    (
        hull_runtime::RunAdmitted,
        oneshot::Receiver<Result<(), RuntimeError>>,
        tokio::sync::mpsc::Receiver<hull_runtime::ProvisionalOutput>,
    ),
    String,
> {
    use hull_runtime::RunAdmissionFailure;

    let not_started =
        "The work was saved, but the provider run did not start. Retry the same work.";
    let hull_runtime::PreparedWorkDelivery {
        admitted,
        mut completion,
        handle,
    } = runtime
        .generate_prepared_work_with_stream(
            plan.run,
            (plan.create.scope, plan.create.task),
            plan.create.owner,
            plan.create.input,
        )
        .map_err(|_| not_started.to_owned())?;
    let admitted = hull_runtime::confirm_run_admission(admitted, &mut completion)
        .await
        .map_err(|failure| match failure {
            RunAdmissionFailure::Rejected(_) => not_started,
            RunAdmissionFailure::Unconfirmed => {
                "The run could not be confirmed for this work. Reload the seat and check its transcript."
            }
            RunAdmissionFailure::WorkerStopped => "Hull stopped before the run could be confirmed.",
        })?;
    Ok((admitted, completion, handle))
}

async fn execute_work_start_operation<T, F>(
    executor: &Handle,
    runtime_message: &'static str,
    executor_message: &'static str,
    future: F,
) -> Result<T, String>
where
    T: Send + 'static,
    F: Future<Output = Result<T, RuntimeError>> + Send + 'static,
{
    executor
        .spawn(future)
        .await
        .map_err(|_| String::from(executor_message))?
        .map_err(|error| {
            let message = if error.is_project_archived() {
                "This project is archived. Unarchive it before starting work."
            } else {
                runtime_message
            };
            String::from(message)
        })
}

fn validate_viewer_path(path: &std::path::Path) -> Result<(), String> {
    if path
        .to_str()
        .is_some_and(|label| crate::format::without_control_and_bidi(label) == label)
    {
        Ok(())
    } else {
        Err("Invalid file path".to_owned())
    }
}

fn routine_target_guidance(requested_seat: Option<(SeatId, String)>) -> String {
    requested_seat.map_or_else(
        || "The user selected Routine intent without a target seat.".to_owned(),
        |(seat_id, name)| {
            format!("The user selected Routine intent and target seat {name} (ID: {seat_id}).")
        },
    )
}

impl From<ReadExecutionError> for ProjectLoadError {
    fn from(error: ReadExecutionError) -> Self {
        match error {
            ReadExecutionError::Busy => Self::Busy,
            ReadExecutionError::Closed => Self::ExecutorStopped,
            ReadExecutionError::TaskFailed(error) => map_join_error(error),
        }
    }
}

fn map_join_error(error: JoinError) -> ProjectLoadError {
    ProjectLoadError::TaskFailed(Arc::new(error))
}

#[cfg(test)]
mod tests;
