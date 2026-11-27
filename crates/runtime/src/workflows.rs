use crate::work_evidence_pages::MerkleAccumulator;
use crate::{Runtime, RuntimeError, WorkExecutionInputV1};
use hull_core::WorkSnapshot;
use hull_core::{
    ArtifactRef, ContentHash, Message, ProjectId, ProjectRelativePath, SeatId, TaskId,
};
use hull_store::{MAX_WORK_EVIDENCE_BYTES, StoreError};
use sha2::{Digest, Sha256};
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

    /// Creates work and pins its authored message before it can be started.
    ///
    /// # Errors
    /// Returns an error if work or its execution input cannot be saved.
    pub async fn create_work_with_message(
        &self,
        input: hull_core::CreateWorkInput,
        message: Message,
    ) -> Result<(), RuntimeError> {
        let project = input.scope.project();
        let task = input.task;
        self.create_work(input).await?;
        let work = self.work_snapshot(project, task, 100).await?;
        if work.execution_input.is_none() {
            let artifact = self
                .write_work_execution_input_artifact(project, task, vec![message])
                .await?;
            self.set_work_execution_input(project, task, 0, artifact)
                .await?;
        }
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
            integrity_commitment: None,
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
        let artifact = self
            .store_call(move |store| store.task_execution_input(project, task))
            .await?
            .ok_or(RuntimeError::from_store(crate::StoreError::Work(
                hull_store::WorkErrorKind::ExecutionInputNotFound,
            )))?;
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
        project_hint: ProjectId,
        task: TaskId,
        owner: SeatId,
        evidence: Vec<ArtifactRef>,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.complete_work_with_evidence_inner(project_hint, task, owner, evidence)
            .await?;
        Ok(())
    }

    pub(super) async fn complete_work_with_evidence_inner(
        &self,
        project_hint: ProjectId,
        task: TaskId,
        owner: SeatId,
        evidence: Vec<ArtifactRef>,
    ) -> Result<(), RuntimeError> {
        if !hull_core::json_size::serialized_json_fits(&evidence, MAX_WORK_EVIDENCE_BYTES)
            .unwrap_or(false)
        {
            return Err(RuntimeError::from_store(StoreError::Read(
                hull_store::ReadErrorKind::LimitExceeded,
            )));
        }
        self.verify_work_artifacts(project_hint, task, evidence.clone())
            .await?;
        self.store_change(None, None, move |store| {
            store.complete_work_with_evidence(task, owner, evidence)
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
        if artifacts
            .iter()
            .any(|artifact| !artifact_path_belongs_to_project(project_hint, &artifact.path))
        {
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
    let file = open_artifact_file(root, artifact)?;
    let expected_length = file
        .metadata()
        .map_err(|_| RuntimeError::ArtifactWrite)?
        .len();
    // A concurrently growing file must not keep a blocking Store operation alive indefinitely.
    let mut reader = file.take(expected_length.saturating_add(1));
    let mut actual_length = 0_u64;
    let mut hash = Sha256::new();
    let mut merkle = artifact
        .integrity_commitment
        .as_ref()
        .map(|_| MerkleAccumulator::new());
    let mut buffer = [0_u8; 8192];
    loop {
        let length = match reader.read(&mut buffer) {
            Ok(length) => length,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(RuntimeError::ArtifactWrite),
        };
        if length == 0 {
            break;
        }
        actual_length = actual_length
            .checked_add(u64::try_from(length).map_err(|_| RuntimeError::ArtifactWrite)?)
            .ok_or(RuntimeError::ArtifactWrite)?;
        let chunk = buffer.get(..length).ok_or(RuntimeError::ArtifactWrite)?;
        hash.update(chunk);
        if let Some(accumulator) = merkle.as_mut() {
            accumulator.update(chunk)?;
        }
    }
    if actual_length != expected_length {
        return Err(RuntimeError::ArtifactWrite);
    }
    let mut actual = String::with_capacity(64);
    for byte in hash.finalize() {
        use std::fmt::Write as _;
        write!(&mut actual, "{byte:02x}").map_err(|_| RuntimeError::ArtifactWrite)?;
    }
    let actual_hash = ContentHash::new(actual).map_err(|_| RuntimeError::ArtifactWrite)?;
    if actual_hash != artifact.content_hash {
        return Err(RuntimeError::ArtifactWrite);
    }
    if let Some(commitment) = artifact.integrity_commitment.as_ref() {
        merkle.ok_or(RuntimeError::ArtifactWrite)?.verify(
            commitment,
            &actual_hash,
            actual_length,
        )?;
    }
    Ok(())
}

pub(super) fn artifact_path_belongs_to_project(
    project: ProjectId,
    path: &ProjectRelativePath,
) -> bool {
    let project_namespace = project.to_string();
    path.as_str()
        .split_once('/')
        .is_some_and(|(namespace, _)| namespace == project_namespace.as_str())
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
    if !artifact_path_belongs_to_project(project, &artifact.path)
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

pub(super) fn open_artifact_file(
    root: &Path,
    artifact: &ArtifactRef,
) -> Result<File, RuntimeError> {
    open_artifact_path(root, &artifact.path)
}

pub(super) fn open_artifact_path(
    root: &Path,
    path: &ProjectRelativePath,
) -> Result<File, RuntimeError> {
    let root = fs::canonicalize(root).map_err(|_| RuntimeError::ArtifactWrite)?;
    let mut candidate = root.clone();
    for component in path.as_str().split('/') {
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
    if !fs::metadata(&resolved)
        .map_err(|_| RuntimeError::ArtifactWrite)?
        .is_file()
    {
        return Err(RuntimeError::ArtifactWrite);
    }
    File::open(resolved).map_err(|_| RuntimeError::ArtifactWrite)
}

fn read_artifact_file(root: &Path, artifact: &ArtifactRef) -> Result<Vec<u8>, RuntimeError> {
    let file = open_artifact_file(root, artifact)?;
    let metadata = file.metadata().map_err(|_| RuntimeError::ArtifactWrite)?;
    if metadata.len() > super::MAX_PROJECT_FILE_BYTES as u64 {
        return Err(RuntimeError::ArtifactWrite);
    }
    let capacity = usize::try_from(metadata.len()).map_err(|_| RuntimeError::ArtifactWrite)?;
    let mut bytes = Vec::with_capacity(capacity);
    file.take((super::MAX_PROJECT_FILE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| RuntimeError::ArtifactWrite)?;
    if bytes.len() > super::MAX_PROJECT_FILE_BYTES
        || ContentHash::sha256(&bytes) != artifact.content_hash
    {
        return Err(RuntimeError::ArtifactWrite);
    }
    Ok(bytes)
}
