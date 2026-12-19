use crate::{Runtime, RuntimeError};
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

    /// Creates work directly requested by the user.
    pub async fn create_user_requested_work(
        &self,
        input: hull_core::CreateWorkInput,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let project = input.scope.project();
        self.store_change(Some(project), None, move |store| {
            store.create_user_requested_work(input)
        })
        .await
    }

    /// Blocks pending work with the reason its owner cannot continue, shown wherever the work is.
    ///
    /// # Errors
    /// Returns an error if the Runtime is shutting down or the task is not the owner's pending work.
    pub async fn block_work(
        &self,
        project: ProjectId,
        task: TaskId,
        owner: SeatId,
        reason: String,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_change(Some(project), None, move |store| {
            store.set_task_blocked(task, owner, Some(reason))
        })
        .await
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

    /// Reads the messages saved with a task, which its seat starts from.
    ///
    /// # Errors
    /// Returns an error when the task/project is invalid or the task has no saved input.
    pub async fn task_input(
        &self,
        project: ProjectId,
        task: TaskId,
    ) -> Result<Vec<Message>, RuntimeError> {
        self.store_call(move |store| store.task_input(project, task))
            .await?
            .ok_or(RuntimeError::from_store(crate::StoreError::Work(
                hull_store::WorkErrorKind::ExecutionInputNotFound,
            )))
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
