use crate::{Runtime, RuntimeError};
use hull_core::{ContentHash, ProjectId, ProjectRelativePath, RunContext};
use hull_store::{ProjectFileWriteError, ProjectMutationAfterImage, atomic_replace_project_file};
use std::{
    io::{Cursor, Read, Seek},
    path::PathBuf,
};
use tokio_util::sync::CancellationToken;

impl Runtime {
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
            gates.entry(project).or_default().clone()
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
    OutcomeUnknown,
    InstalledButUnrecorded(RuntimeError),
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
        self.inner
            .store_workers
            .call(self.inner.store.clone(), move |store| {
                let _admission = admission;
                let result = (|| -> Result<_, ProjectMutationWriteError> {
                    if cancellation.is_cancelled() {
                        return Err(ProjectMutationWriteError::Runtime(RuntimeError::Provider(
                            hull_providers::ProviderError::Cancelled,
                        )));
                    }
                    let capture = store
                        .capture_project_mutation_before(
                            root.clone(), project, run, seat, tool_round, &path,
                        )
                        .map_err(RuntimeError::Store)?;
                    let discard = || {
                        if capture.newly_captured
                            && store
                                .discard_project_mutation_capture(project, run, seat, tool_round, &path)
                                .is_err()
                        {
                            tracing::warn!(%project, %run, "could not discard project mutation capture");
                        }
                    };
                    if expected_hash
                        .as_ref()
                        .is_some_and(|expected| Some(expected) != capture.observed_hash.as_ref())
                    {
                        discard();
                        return Ok(None);
                    }
                    if cancellation.is_cancelled() {
                        discard();
                        return Err(ProjectMutationWriteError::Runtime(RuntimeError::Provider(
                            hull_providers::ProviderError::Cancelled,
                        )));
                    }
                    let installed = atomic_replace_project_file(
                        &root, &path, capture.observed_hash.as_ref(), Some(after),
                    );
                    let Some(new_hash) = (match installed {
                        Ok(hash) => hash,
                        Err(ProjectFileWriteError::Conflict) => {
                            discard();
                            return Ok(None);
                        }
                        Err(ProjectFileWriteError::InvalidPath) => {
                            discard();
                            return Err(ProjectMutationWriteError::InvalidPath);
                        }
                        Err(ProjectFileWriteError::Io) => {
                            return Err(ProjectMutationWriteError::OutcomeUnknown);
                        }
                    }) else {
                        return Err(ProjectMutationWriteError::OutcomeUnknown);
                    };
                    if capture.snapshot_available {
                        let image = ProjectMutationAfterImage {
                            path: path.clone(),
                            after_hash: Some(new_hash.clone()),
                        };
                        store
                            .complete_project_mutation_snapshots(
                                project, run, seat, tool_round, std::slice::from_ref(&image),
                            )
                            .map_err(|error| ProjectMutationWriteError::InstalledButUnrecorded(
                                RuntimeError::Store(error),
                            ))?;
                    } else if capture.undo_unavailable_on_install {
                        store
                            .mark_project_mutation_undo_unavailable(project, run, seat, tool_round)
                            .map_err(|error| ProjectMutationWriteError::InstalledButUnrecorded(
                                RuntimeError::Store(error),
                            ))?;
                    }
                    Ok(Some(ProjectMutationWriteResult {
                        path,
                        new_hash,
                        undo_unavailable: !capture.snapshot_available || capture.undo_unavailable_on_install,
                    }))
                })();
                Ok(result)
            })
            .await
            .map_err(|error| match error {
                RuntimeError::StoreWorkerFailed => ProjectMutationWriteError::OutcomeUnknown,
                error => ProjectMutationWriteError::from(error),
            })?
    }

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
        if self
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
            .is_err()
        {
            tracing::warn!(%project, %run, "could not discard project mutation capture");
        }
    }
}
