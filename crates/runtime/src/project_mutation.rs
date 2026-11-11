use crate::{Runtime, RuntimeError};
use hull_core::{ContentHash, ProjectId, ProjectRelativePath, RunContext};
use hull_store::{ProjectFileWriteError, ProjectMutationAfterImage, atomic_replace_project_file};
use std::{
    io::{Cursor, Read, Seek},
    path::PathBuf,
    sync::Arc,
};
use tokio_util::sync::CancellationToken;

impl Runtime {
    pub(super) async fn discard_capture_if_new(
        &self,
        project: ProjectId,
        context: &ProjectMutationContext,
        path: &ProjectRelativePath,
        newly_captured: bool,
    ) {
        if !newly_captured {
            return;
        }
        let run = context.run.run;
        let seat = context.run.owner;
        let tool_round = context.tool_round;
        let capture_path = path.clone();
        if let Err(error) = self
            .store_call(move |store| {
                store.discard_project_mutation_capture(
                    project,
                    run,
                    seat,
                    tool_round,
                    &capture_path,
                )
            })
            .await
        {
            tracing::warn!(%error, %project, %run, "could not discard project mutation capture");
        }
    }

    pub(crate) async fn project_write_lock(
        &self,
        project: ProjectId,
    ) -> tokio::sync::OwnedMutexGuard<()> {
        let gate = {
            let mut gates = self
                .inner
                .project_write_locks
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            gates
                .entry(project)
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
                .clone()
        };
        gate.lock_owned().await
    }
}

/// Dispatch-authored identity for one tool round that may mutate project files.
///
/// This stays internal so tool implementations cannot forge a run or round from input.
#[derive(Clone)]
pub(crate) struct ProjectMutationContext {
    pub(crate) run: RunContext,
    pub(crate) tool_round: u64,
}

pub(crate) struct ProjectMutationWriteResult {
    pub(crate) path: ProjectRelativePath,
    pub(crate) new_hash: ContentHash,
    pub(crate) undo_unavailable: bool,
}

#[derive(Debug)]
pub(crate) enum ProjectMutationWriteError {
    Runtime(RuntimeError),
    InvalidPath,
    Io,
}

impl From<RuntimeError> for ProjectMutationWriteError {
    fn from(error: RuntimeError) -> Self {
        match error {
            RuntimeError::Store(error)
                if error.is_kind(&hull_store::StoreError::InvalidProjectFilePath) =>
            {
                Self::InvalidPath
            }
            error => Self::Runtime(error),
        }
    }
}

impl ProjectMutationContext {
    pub(crate) fn new(run: RunContext, tool_round: u64) -> Option<Self> {
        (tool_round > 0).then_some(Self { run, tool_round })
    }
}

impl Runtime {
    /// Captures this round's first before-image, then atomically replaces one project file.
    /// Repeated writes to one path retain the original before-image.
    #[expect(
        clippy::too_many_arguments,
        reason = "The mutation needs the project, access context, path, content, and cancellation token."
    )]
    pub(crate) async fn write_project_file_for_turn(
        &self,
        project: ProjectId,
        root: PathBuf,
        context: &ProjectMutationContext,
        path: ProjectRelativePath,
        expected_hash: Option<ContentHash>,
        bytes: Vec<u8>,
        cancellation: CancellationToken,
    ) -> Result<Option<ProjectMutationWriteResult>, ProjectMutationWriteError> {
        self.write_project_file_from_reader_for_turn(
            project,
            root,
            context,
            path,
            expected_hash,
            Cursor::new(bytes),
            cancellation,
        )
        .await
    }

    /// Captures and atomically installs a project mutation from a seekable output.
    #[expect(
        clippy::too_many_arguments,
        reason = "The write keeps the access context, before-image checks, reader, and cancellation together."
    )]
    #[expect(
        clippy::too_many_lines,
        reason = "Admission, before-image capture, hash checks, and install outcomes stay ordered here."
    )]
    pub(crate) async fn write_project_file_from_reader_for_turn<R>(
        &self,
        project: ProjectId,
        root: PathBuf,
        context: &ProjectMutationContext,
        path: ProjectRelativePath,
        expected_hash: Option<ContentHash>,
        after: R,
        cancellation: CancellationToken,
    ) -> Result<Option<ProjectMutationWriteResult>, ProjectMutationWriteError>
    where
        R: Read + Seek + Send + 'static,
    {
        let admission = self.project_write_lock(project).await;
        if cancellation.is_cancelled() {
            return Err(ProjectMutationWriteError::Runtime(RuntimeError::Provider(
                hull_providers::ProviderError::Cancelled,
            )));
        }
        let run = context.run.run;
        let seat = context.run.owner;
        let tool_round = context.tool_round;
        let capture_root = root;
        let capture_path = path.clone();
        let write_path = path.clone();
        let expected_hash_for_write = expected_hash.clone();
        let cancellation_for_write = cancellation.clone();
        self.store_call(move |store| {
            let _admission = admission;
            let result = (|| {
                let capture = store
                    .capture_project_mutation_before(
                        capture_root.clone(),
                        project,
                        run,
                        seat,
                        tool_round,
                        &capture_path,
                    )
                    .map_err(|error| ProjectMutationWriteError::Runtime(error.into()))?;
                let discard = || {
                    if capture.newly_captured
                        && let Err(error) = store.discard_project_mutation_capture(
                            project,
                            run,
                            seat,
                            tool_round,
                            &capture_path,
                        )
                    {
                        tracing::warn!(%error, "Failed to discard unused project mutation capture");
                    }
                };
                if expected_hash_for_write
                    .as_ref()
                    .is_some_and(|expected| Some(expected) != capture.observed_hash.as_ref())
                {
                    discard();
                    return Ok(None);
                }
                if cancellation_for_write.is_cancelled() {
                    discard();
                    return Err(ProjectMutationWriteError::Runtime(RuntimeError::Provider(
                        hull_providers::ProviderError::Cancelled,
                    )));
                }
                let installed = atomic_replace_project_file(
                    &capture_root,
                    &write_path,
                    capture.observed_hash.as_ref(),
                    Some(after),
                );
                let new_hash = match installed {
                    Ok(Some(hash)) => hash,
                    Ok(None) | Err(ProjectFileWriteError::Io) => {
                        discard();
                        return Err(ProjectMutationWriteError::Io);
                    }
                    Err(ProjectFileWriteError::Conflict) => {
                        discard();
                        return Ok(None);
                    }
                    Err(ProjectFileWriteError::InvalidPath) => {
                        discard();
                        return Err(ProjectMutationWriteError::InvalidPath);
                    }
                };
                if capture.snapshot_available {
                    let image = ProjectMutationAfterImage {
                        path: write_path,
                        after_hash: Some(new_hash.clone()),
                    };
                    store
                        .complete_project_mutation_snapshots(
                            project,
                            run,
                            seat,
                            tool_round,
                            std::slice::from_ref(&image),
                        )
                        .map_err(|error| ProjectMutationWriteError::Runtime(error.into()))?;
                } else if capture.undo_unavailable_on_install {
                    store
                        .mark_project_mutation_undo_unavailable(project, run, seat, tool_round)
                        .map_err(|error| ProjectMutationWriteError::Runtime(error.into()))?;
                }
                Ok(Some(ProjectMutationWriteResult {
                    path,
                    new_hash,
                    undo_unavailable: !capture.snapshot_available
                        || capture.undo_unavailable_on_install,
                }))
            })();
            Ok(result)
        })
        .await?
    }
}
