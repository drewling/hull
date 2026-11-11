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
    Io,
    OutcomeUnknown,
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
    #[allow(clippy::too_many_arguments)]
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
    #[allow(clippy::too_many_arguments)]
    #[allow(clippy::too_many_lines)] // Admission, before-image capture, hash checks, and install outcomes stay ordered here.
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
        let _admission = self.project_write_lock(project).await;
        if cancellation.is_cancelled() {
            return Err(ProjectMutationWriteError::Runtime(RuntimeError::Provider(
                hull_providers::ProviderError::Cancelled,
            )));
        }
        let run = context.run.run;
        let seat = context.run.owner;
        let tool_round = context.tool_round;
        let capture_root = root.clone();
        let capture_path = path.clone();
        let capture = self
            .store_call(move |store| {
                store.capture_project_mutation_before(
                    capture_root,
                    project,
                    run,
                    seat,
                    tool_round,
                    &capture_path,
                )
            })
            .await?;

        if expected_hash
            .as_ref()
            .is_some_and(|expected| Some(expected) != capture.observed_hash.as_ref())
        {
            self.discard_capture_if_new(project, context, &path, capture.newly_captured)
                .await;
            return Ok(None);
        }
        if cancellation.is_cancelled() {
            self.discard_capture_if_new(project, context, &path, capture.newly_captured)
                .await;
            return Err(ProjectMutationWriteError::Runtime(RuntimeError::Provider(
                hull_providers::ProviderError::Cancelled,
            )));
        }

        let write_root = root.clone();
        let write_path = path.clone();
        let observed_hash = capture.observed_hash.clone();
        let installed = tokio::task::spawn_blocking(move || {
            atomic_replace_project_file(
                &write_root,
                &write_path,
                observed_hash.as_ref(),
                Some(after),
            )
        })
        .await;
        let installed = match installed {
            Ok(installed) => installed,
            Err(_) => {
                crate::project_edit::invalidate_read(self, seat, &root, path.as_str());
                return Err(ProjectMutationWriteError::OutcomeUnknown);
            }
        };

        let Some(new_hash) = (match installed {
            Ok(hash) => hash,
            Err(ProjectFileWriteError::Conflict) => {
                self.discard_capture_if_new(project, context, &path, capture.newly_captured)
                    .await;
                return Ok(None);
            }
            Err(ProjectFileWriteError::InvalidPath) => {
                self.discard_capture_if_new(project, context, &path, capture.newly_captured)
                    .await;
                return Err(ProjectMutationWriteError::InvalidPath);
            }
            Err(ProjectFileWriteError::Io) => {
                self.discard_capture_if_new(project, context, &path, capture.newly_captured)
                    .await;
                return Err(ProjectMutationWriteError::Io);
            }
        }) else {
            crate::project_edit::invalidate_read(self, seat, &root, path.as_str());
            return Err(ProjectMutationWriteError::OutcomeUnknown);
        };

        let completion = if capture.snapshot_available {
            let image = ProjectMutationAfterImage {
                path: path.clone(),
                after_hash: Some(new_hash.clone()),
            };
            self.store_call(move |store| {
                store.complete_project_mutation_snapshots(
                    project,
                    run,
                    seat,
                    tool_round,
                    std::slice::from_ref(&image),
                )
            })
            .await
        } else if capture.undo_unavailable_on_install {
            self.store_call(move |store| {
                store.mark_project_mutation_undo_unavailable(project, run, seat, tool_round)
            })
            .await
        } else {
            Ok(())
        };
        if completion.is_err() {
            crate::project_edit::invalidate_read(self, seat, &root, path.as_str());
            return Err(ProjectMutationWriteError::OutcomeUnknown);
        }
        crate::project_edit::record_read(self, seat, &root, &path, new_hash.clone());

        Ok(Some(ProjectMutationWriteResult {
            path,
            new_hash,
            undo_unavailable: !capture.snapshot_available || capture.undo_unavailable_on_install,
        }))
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
        let path = path.clone();
        let _ = self
            .store_call(move |store| {
                store.discard_project_mutation_capture(project, run, seat, tool_round, &path)
            })
            .await;
    }
}
