use crate::{Runtime, RuntimeCommand, RuntimeError, WorkExecutionInputV1};
use hull_core::{
    ArtifactRef, CommandId, ContentHash, Message, OwnerFence, ProjectId, ProjectRelativePath,
    QueueItemId, SourceRevision, TaskId,
};
use hull_providers::ProviderEffort;
use hull_store::{CommitReceipt, WorkSnapshot};
use std::{
    fs::{self, File},
    io::Read,
    path::Path,
};

pub(super) const WORK_SNAPSHOT_LIMIT: usize = 500;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct CliTaskExecutionInputV2 {
    version: u32,
    pub messages: Vec<Message>,
    pub retry: CliTaskRetryOptions,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub(crate) enum CliTaskRetryOptions {
    SeatSelected {
        authored_effort: Option<ProviderEffort>,
        authored_max_output_tokens: Option<u32>,
    },
    ExplicitRoute {
        route: String,
        source_revision: SourceRevision,
        authored_effort: Option<ProviderEffort>,
        authored_max_output_tokens: Option<u32>,
        effective_effort: Option<ProviderEffort>,
        effective_max_output_tokens: Option<u32>,
    },
}

impl CliTaskExecutionInputV2 {
    fn validate(&self) -> Result<(), RuntimeError> {
        if self.version != 2 || self.messages.is_empty() || self.messages.len() > 128 {
            return Err(RuntimeError::InvalidWorkExecutionInput);
        }
        if let CliTaskRetryOptions::ExplicitRoute { route, .. } = &self.retry
            && route.trim().is_empty()
        {
            return Err(RuntimeError::InvalidWorkExecutionInput);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RetryableCliTaskInput {
    pub messages: Vec<Message>,
    pub retry: CliTaskRetryOptions,
}

impl Runtime {
    pub(super) async fn submit_workflow_command(
        &self,
        command: RuntimeCommand,
    ) -> Result<CommitReceipt, RuntimeError> {
        match command {
            RuntimeCommand::CreateMission { input } => {
                self.store_call(move |store| store.create_mission(input))
                    .await
            }
            RuntimeCommand::CreateSlice { input } => {
                self.store_call(move |store| store.create_slice(input))
                    .await
            }
            RuntimeCommand::CreateWork { input } => {
                self.store_call(move |store| store.create_work(input)).await
            }
            RuntimeCommand::HandoffWork {
                command_id,
                task,
                source,
                successor,
                from_owner,
                to_owner,
                fence,
                context,
            } => {
                let project = self
                    .store_call(move |store| store.project_for_queue_item(source))
                    .await?;
                self.reconcile_project_startup(project, crate::DEFAULT_STARTUP_RECOVERY_LIMIT)
                    .await?;
                self.store_call(move |store| {
                    store.handoff_with_context(
                        command_id, task, source, successor, from_owner, to_owner, fence, &context,
                    )
                })
                .await
            }
            RuntimeCommand::SetObligationBlocked {
                command_id,
                task,
                item,
                expected_queue_version,
                fence,
                reason,
            } => {
                self.store_call(move |store| {
                    store.set_obligation_blocked(
                        command_id,
                        task,
                        item,
                        expected_queue_version,
                        fence,
                        reason,
                    )
                })
                .await
            }
            RuntimeCommand::AttachWorkEvidence { .. }
            | RuntimeCommand::CompleteWorkWithEvidence { .. } => {
                self.submit_work_evidence_command(command).await
            }
            RuntimeCommand::AcceptWork {
                command_id,
                task,
                actor,
                expected_work_revision,
                evidence,
            } => {
                self.store_call(move |store| {
                    store.accept_work(command_id, task, actor, expected_work_revision, evidence)
                })
                .await
            }
            _ => unreachable!("non-workflow command reached workflow dispatcher"),
        }
    }

    async fn submit_work_evidence_command(
        &self,
        command: RuntimeCommand,
    ) -> Result<CommitReceipt, RuntimeError> {
        match command {
            RuntimeCommand::AttachWorkEvidence {
                command_id,
                project,
                task,
                item,
                expected_work_revision,
                fence,
                artifact,
            } => {
                self.attach_work_evidence(
                    command_id,
                    project,
                    task,
                    item,
                    expected_work_revision,
                    fence,
                    artifact,
                )
                .await
            }
            RuntimeCommand::CompleteWorkWithEvidence {
                command_id,
                project,
                task,
                item,
                expected_work_revision,
                fence,
                evidence,
            } => {
                self.complete_work_with_evidence(
                    command_id,
                    project,
                    task,
                    item,
                    expected_work_revision,
                    fence,
                    evidence,
                )
                .await
            }
            _ => unreachable!("non-evidence command reached evidence dispatcher"),
        }
    }

    /// Reads the durable work intent, obligation chain, evidence, and acceptance from one Store snapshot.
    ///
    /// # Errors
    ///
    /// Returns a Store or worker error when the task is absent, outside the project, over the bounded
    /// snapshot limit, or the Runtime is shutting down.
    pub async fn work_snapshot(
        &self,
        project: ProjectId,
        task: TaskId,
        limit: usize,
    ) -> Result<WorkSnapshot, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.work_snapshot(project, task, limit))
            .await
    }

    /// Writes a deterministic, content-addressed artifact containing the user's authored messages.
    /// The caller pins the returned reference with `SetWorkExecutionInput` before dispatch.
    ///
    /// # Errors
    /// Returns an error if the task is not in the project or the artifact cannot be written.
    pub async fn write_work_execution_input_artifact(
        &self,
        project: ProjectId,
        task: TaskId,
        messages: Vec<Message>,
    ) -> Result<ArtifactRef, RuntimeError> {
        let snapshot = self
            .work_snapshot(project, task, WORK_SNAPSHOT_LIMIT)
            .await?;
        if snapshot.scope.project() != project || snapshot.task != task || messages.is_empty() {
            return Err(RuntimeError::InvalidWorkExecutionInput);
        }
        self.write_task_execution_input_artifact(project, task, messages)
            .await
    }

    /// Writes an immutable input artifact before an atomic task-and-input Store admission.
    ///
    /// The artifact may be orphaned if the later Store transaction fails. Artifacts are never
    /// removed by this path because a receipt replay or another durable reference may own them.
    ///
    /// # Errors
    /// Returns an error if the input is invalid, too large, or cannot be written.
    pub async fn write_task_execution_input_artifact(
        &self,
        project: ProjectId,
        task: TaskId,
        messages: Vec<Message>,
    ) -> Result<ArtifactRef, RuntimeError> {
        if messages.is_empty() || messages.len() > 128 {
            return Err(RuntimeError::InvalidWorkExecutionInput);
        }
        let bytes = serde_json::to_vec(&WorkExecutionInputV1 {
            version: 1,
            messages,
        })
        .map_err(|_| RuntimeError::CommandPayloadEncoding)?;
        self.write_execution_input_bytes(project, task, bytes).await
    }

    pub(crate) async fn write_cli_task_execution_input_artifact(
        &self,
        project: ProjectId,
        task: TaskId,
        messages: Vec<Message>,
        retry: CliTaskRetryOptions,
    ) -> Result<ArtifactRef, RuntimeError> {
        let input = CliTaskExecutionInputV2 {
            version: 2,
            messages,
            retry,
        };
        input.validate()?;
        let bytes = serde_json::to_vec(&input).map_err(|_| RuntimeError::CommandPayloadEncoding)?;
        self.write_execution_input_bytes(project, task, bytes).await
    }

    async fn write_execution_input_bytes(
        &self,
        project: ProjectId,
        task: TaskId,
        bytes: Vec<u8>,
    ) -> Result<ArtifactRef, RuntimeError> {
        if bytes.len() > super::MAX_PROJECT_FILE_BYTES {
            return Err(RuntimeError::InvalidWorkExecutionInput);
        }
        let path = ProjectRelativePath::new(format!("{project}/work-execution-inputs/{task}.json"))
            .map_err(|_| RuntimeError::InvalidWorkExecutionInput)?;
        let artifact = ArtifactRef {
            path: path.clone(),
            content_hash: ContentHash::sha256(&bytes),
            media_type: Some("application/json".to_owned()),
        };
        let artifact_root = self.inner.artifact_root.clone();
        let artifact_path = artifact_root.join(path.as_str());
        self.blocking_call(move || super::write_artifact(&artifact_path, &bytes))
            .await?;
        Ok(artifact)
    }

    /// Reads an ordinary or W2a task's pinned authored input from its project-scoped artifact.
    ///
    /// # Errors
    /// Returns an error when the task/project is invalid, the pin is absent, or the artifact fails
    /// integrity or schema validation.
    pub async fn task_execution_input(
        &self,
        project: ProjectId,
        task: TaskId,
    ) -> Result<WorkExecutionInputV1, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let artifact = self
            .store_call(move |store| store.task_execution_input(project, task))
            .await?
            .ok_or(RuntimeError::Store(
                crate::StoreError::WorkExecutionInputNotFound,
            ))?;
        let artifact_root = self.inner.artifact_root.clone();
        self.blocking_call(move || read_work_execution_input(&artifact_root, project, &artifact))
            .await
    }

    /// Reads the pinned user input only when the task has exactly one eligible pending owner and
    /// no admitted run, then verifies the artifact before the caller retries that same task.
    ///
    /// # Errors
    /// Returns a Store error if the task is not safely retryable, or an artifact error if the
    /// durable input is unavailable or fails integrity validation.
    pub async fn retryable_task_execution_input(
        &self,
        project: ProjectId,
        task: TaskId,
        owner: hull_core::SeatId,
    ) -> Result<WorkExecutionInputV1, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let artifact = self
            .store_call(move |store| store.task_execution_input_for_retry(project, task, owner))
            .await?;
        let artifact_root = self.inner.artifact_root.clone();
        self.blocking_call(move || read_work_execution_input(&artifact_root, project, &artifact))
            .await
    }

    pub(crate) async fn retryable_cli_task_execution_input(
        &self,
        project: ProjectId,
        task: TaskId,
        owner: hull_core::SeatId,
    ) -> Result<RetryableCliTaskInput, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let artifact = self
            .store_call(move |store| store.task_execution_input_for_retry(project, task, owner))
            .await?;
        let artifact_root = self.inner.artifact_root.clone();
        self.blocking_call(move || {
            read_retryable_cli_task_input(&artifact_root, project, &artifact)
        })
        .await
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "The helper preserves the canonical Store receipt tuple plus a non-authoritative project lookup hint."
    )]
    pub(super) async fn attach_work_evidence(
        &self,
        command_id: CommandId,
        project_hint: ProjectId,
        task: TaskId,
        item: QueueItemId,
        expected_work_revision: u64,
        fence: OwnerFence,
        artifact: ArtifactRef,
    ) -> Result<CommitReceipt, RuntimeError> {
        let replay_artifact = artifact.clone();
        if let Some(receipt) = self
            .store_call(move |store| {
                store.attach_work_evidence_receipt(
                    command_id,
                    task,
                    item,
                    expected_work_revision,
                    fence,
                    &replay_artifact,
                )
            })
            .await?
        {
            return Ok(receipt);
        }

        self.verify_work_artifacts(project_hint, task, vec![artifact.clone()])
            .await?;
        self.store_call(move |store| {
            store.attach_work_evidence(
                command_id,
                task,
                item,
                expected_work_revision,
                fence,
                artifact,
            )
        })
        .await
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "The helper preserves the canonical Store receipt tuple plus a non-authoritative project lookup hint."
    )]
    pub(super) async fn complete_work_with_evidence(
        &self,
        command_id: CommandId,
        project_hint: ProjectId,
        task: TaskId,
        item: QueueItemId,
        expected_work_revision: u64,
        fence: OwnerFence,
        evidence: Vec<ArtifactRef>,
    ) -> Result<CommitReceipt, RuntimeError> {
        let replay_evidence = evidence.clone();
        if let Some(receipt) = self
            .store_call(move |store| {
                store.work_completion_receipt(
                    command_id,
                    task,
                    item,
                    expected_work_revision,
                    fence,
                    &replay_evidence,
                )
            })
            .await?
        {
            return Ok(receipt);
        }

        self.verify_work_artifacts(project_hint, task, evidence.clone())
            .await?;
        self.store_call(move |store| {
            store.complete_work_with_evidence(
                command_id,
                task,
                item,
                expected_work_revision,
                fence,
                evidence,
            )
        })
        .await
    }

    pub(super) async fn verify_work_artifacts(
        &self,
        project_hint: ProjectId,
        task: TaskId,
        artifacts: Vec<ArtifactRef>,
    ) -> Result<(), RuntimeError> {
        if artifacts.is_empty() {
            return Ok(());
        }
        let snapshot = self
            .store_call(move |store| store.work_snapshot(project_hint, task, WORK_SNAPSHOT_LIMIT))
            .await?;
        if snapshot.task != task || snapshot.scope.project() != project_hint {
            return Err(RuntimeError::ArtifactWrite);
        }
        let project_namespace = project_hint.to_string();
        if artifacts.iter().any(|artifact| {
            artifact
                .path
                .as_str()
                .split_once('/')
                .is_none_or(|(namespace, _)| namespace != project_namespace)
        }) {
            return Err(RuntimeError::ArtifactWrite);
        }

        let artifact_root = self.inner.artifact_root.clone();
        self.blocking_call(move || {
            for artifact in artifacts {
                verify_artifact_file(&artifact_root, &artifact)?;
            }
            Ok(())
        })
        .await
    }
}

pub(super) fn verify_artifact_file(
    root: &Path,
    artifact: &ArtifactRef,
) -> Result<(), RuntimeError> {
    read_artifact_file(root, artifact).map(|_| ())
}

pub(super) fn read_work_execution_input(
    root: &Path,
    project: ProjectId,
    artifact: &ArtifactRef,
) -> Result<WorkExecutionInputV1, RuntimeError> {
    match read_execution_input_json(root, project, artifact)? {
        ExecutionInputJson::V1(input) => Ok(input),
        ExecutionInputJson::V2(input) => Ok(WorkExecutionInputV1 {
            version: 1,
            messages: input.messages,
        }),
    }
}

fn read_retryable_cli_task_input(
    root: &Path,
    project: ProjectId,
    artifact: &ArtifactRef,
) -> Result<RetryableCliTaskInput, RuntimeError> {
    match read_execution_input_json(root, project, artifact)? {
        ExecutionInputJson::V2(input) => {
            input.validate()?;
            Ok(RetryableCliTaskInput {
                messages: input.messages,
                retry: input.retry,
            })
        }
        ExecutionInputJson::V1(_) => Err(RuntimeError::TaskRetryOptionsUnavailable),
    }
}

enum ExecutionInputJson {
    V1(WorkExecutionInputV1),
    V2(CliTaskExecutionInputV2),
}

fn read_execution_input_json(
    root: &Path,
    project: ProjectId,
    artifact: &ArtifactRef,
) -> Result<ExecutionInputJson, RuntimeError> {
    if artifact
        .path
        .as_str()
        .split_once('/')
        .is_none_or(|(namespace, _)| namespace != project.to_string())
        || artifact
            .media_type
            .as_deref()
            .is_some_and(|media_type| media_type != "application/json")
    {
        return Err(RuntimeError::InvalidWorkExecutionInput);
    }
    let bytes = read_artifact_file(root, artifact)?;
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|_| RuntimeError::InvalidWorkExecutionInput)?;
    match value.get("version").and_then(serde_json::Value::as_u64) {
        Some(1) => {
            let input: WorkExecutionInputV1 = serde_json::from_value(value)
                .map_err(|_| RuntimeError::InvalidWorkExecutionInput)?;
            if input.messages.is_empty() || input.messages.len() > 128 {
                return Err(RuntimeError::InvalidWorkExecutionInput);
            }
            Ok(ExecutionInputJson::V1(input))
        }
        Some(2) => {
            let input: CliTaskExecutionInputV2 = serde_json::from_value(value)
                .map_err(|_| RuntimeError::InvalidWorkExecutionInput)?;
            input.validate()?;
            Ok(ExecutionInputJson::V2(input))
        }
        _ => Err(RuntimeError::InvalidWorkExecutionInput),
    }
}

fn read_artifact_file(root: &Path, artifact: &ArtifactRef) -> Result<Vec<u8>, RuntimeError> {
    let root = fs::canonicalize(root).map_err(|_| RuntimeError::ArtifactWrite)?;
    let mut candidate = root.clone();
    for component in artifact.path.as_str().split('/') {
        candidate.push(component);
        let metadata = fs::symlink_metadata(&candidate).map_err(|_| RuntimeError::ArtifactWrite)?;
        if metadata.file_type().is_symlink() {
            return Err(RuntimeError::ArtifactWrite);
        }
    }
    let resolved = fs::canonicalize(&candidate).map_err(|_| RuntimeError::ArtifactWrite)?;
    if !resolved.starts_with(&root) {
        return Err(RuntimeError::ArtifactWrite);
    }
    let metadata = fs::metadata(&resolved).map_err(|_| RuntimeError::ArtifactWrite)?;
    if !metadata.is_file() || metadata.len() > super::MAX_PROJECT_FILE_BYTES as u64 {
        return Err(RuntimeError::ArtifactWrite);
    }
    let capacity = usize::try_from(metadata.len()).map_err(|_| RuntimeError::ArtifactWrite)?;
    let mut bytes = Vec::with_capacity(capacity);
    File::open(resolved)
        .and_then(|file| {
            file.take((super::MAX_PROJECT_FILE_BYTES + 1) as u64)
                .read_to_end(&mut bytes)
        })
        .map_err(|_| RuntimeError::ArtifactWrite)?;
    if bytes.len() > super::MAX_PROJECT_FILE_BYTES
        || ContentHash::sha256(&bytes) != artifact.content_hash
    {
        return Err(RuntimeError::ArtifactWrite);
    }
    Ok(bytes)
}
