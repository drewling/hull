use crate::{Runtime, RuntimeError, WorkExecutionInputV1};
use hull_core::WorkSnapshot;
use hull_core::{
    ArtifactRef, CommandId, ContentHash, Message, ProjectId, ProjectRelativePath, SeatId, TaskId,
};
use hull_store::{CommitReceipt, MAX_WORK_OUTCOME_EVIDENCE_REFS, StoreError};
use std::{
    fs::{self, File},
    io::Read,
    path::Path,
};

pub(super) const WORK_SNAPSHOT_LIMIT: usize = 500;

impl Runtime {
    /// Records the user's explicit acceptance of a completed task.
    ///
    /// # Errors
    /// Returns an error when the Runtime is shutting down or the task cannot be accepted.
    pub async fn accept_task(
        &self,
        task: TaskId,
        actor: hull_core::Actor,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_change(None, None, move |store| store.accept_task(task, actor))
            .await
    }

    /// Creates a work item.
    ///
    /// # Errors
    /// Returns an error if the runtime is shutting down or the store rejects the work.
    pub async fn create_work(&self, input: hull_core::CreateWorkInput) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let project = input.scope.project();
        self.store_change(Some(project), None, move |store| store.create_work(input))
            .await?;
        Ok(())
    }

    /// Reads a bounded live page of project tasks and coherent total/pending counts.
    ///
    /// Pages are independent snapshots; concurrent writes may change later pages.
    ///
    /// # Errors
    /// Returns an error if Runtime is shutting down or the page cannot be read.
    pub async fn project_work_page(
        &self,
        project: ProjectId,
        after: Option<TaskId>,
        limit: usize,
    ) -> Result<hull_core::ProjectWorkPage, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.project_work_page(project, after, limit))
            .await
    }

    /// Reads task intent, evidence, and outcome from one Store snapshot.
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
    /// The caller pins the returned reference with `set_work_execution_input` before dispatch.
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
        if bytes.len() > super::MAX_PROJECT_FILE_BYTES {
            return Err(RuntimeError::InvalidWorkExecutionInput);
        }
        let content_hash = ContentHash::sha256(&bytes);
        let path = ProjectRelativePath::new(format!(
            "{project}/work-execution-inputs/{task}/{}.json",
            content_hash.as_str()
        ))
        .map_err(|_| RuntimeError::InvalidWorkExecutionInput)?;
        let artifact = ArtifactRef {
            path: path.clone(),
            content_hash,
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

    /// Completes a task with verified evidence.
    ///
    /// # Errors
    /// Returns an error if the evidence or task is invalid.
    pub async fn complete_work_with_evidence(
        &self,
        command_id: CommandId,
        project_hint: ProjectId,
        task: TaskId,
        owner: SeatId,
        evidence: Vec<ArtifactRef>,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.complete_work_with_evidence_inner(command_id, project_hint, task, owner, evidence)
            .await?;
        Ok(())
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "The helper preserves the canonical Store receipt tuple plus a non-authoritative project lookup hint."
    )]
    pub(super) async fn complete_work_with_evidence_inner(
        &self,
        command_id: CommandId,
        project_hint: ProjectId,
        task: TaskId,
        owner: SeatId,
        evidence: Vec<ArtifactRef>,
    ) -> Result<CommitReceipt, RuntimeError> {
        if evidence.len() > MAX_WORK_OUTCOME_EVIDENCE_REFS {
            return Err(StoreError::LimitExceeded.into());
        }
        self.verify_work_artifacts(project_hint, task, evidence.clone())
            .await?;
        self.store_change(None, None, move |store| {
            store.complete_work_with_evidence(command_id, task, owner, evidence)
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

enum ExecutionInputJson {
    V1(WorkExecutionInputV1),
    V2(WorkExecutionInputV1),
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
            let input: WorkExecutionInputV1 = serde_json::from_value(value)
                .map_err(|_| RuntimeError::InvalidWorkExecutionInput)?;
            if input.version != 2 || input.messages.is_empty() || input.messages.len() > 128 {
                return Err(RuntimeError::InvalidWorkExecutionInput);
            }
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
