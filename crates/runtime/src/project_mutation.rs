use crate::{Runtime, RuntimeError};
use hull_core::{ContentHash, OwnerFence, ProjectId, ProjectRelativePath, RunContext};
use hull_store::{ProjectFileWriteError, ProjectMutationAfterImage, atomic_replace_project_file};
use std::{
    io::{Cursor, Read, Seek},
    path::PathBuf,
};
use tokio_util::sync::CancellationToken;

/// Dispatch-authored identity for one tool round that may mutate project files.
///
/// This stays internal so tool implementations cannot forge an owner fence or round from input.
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
    pub(crate) fn new(run: RunContext, tool_round: u64, _operation: ProjectId) -> Option<Self> {
        (tool_round > 0).then_some(Self { run, tool_round })
    }

    pub(crate) fn fence(&self) -> OwnerFence {
        self.run.owner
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
        let _admission = self.project_write_admission_gate(project).await;
        if cancellation.is_cancelled() {
            return Err(ProjectMutationWriteError::Runtime(RuntimeError::Provider(
                hull_providers::ProviderError::Cancelled,
            )));
        }
        let run = context.run.run;
        let fence = context.fence();
        let seat = fence.seat;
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
                    fence,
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
        .await
        .map_err(|_| ProjectMutationWriteError::Runtime(RuntimeError::EffectOutcomeUncertain))?;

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
            return Err(ProjectMutationWriteError::Io);
        };

        if capture.snapshot_available {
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
                    fence,
                )
            })
            .await
            .map_err(|_| {
                ProjectMutationWriteError::Runtime(RuntimeError::EffectOutcomeUncertain)
            })?;
        } else if capture.undo_unavailable_on_install {
            self.store_call(move |store| {
                store.mark_project_mutation_undo_unavailable(project, run, seat, tool_round, fence)
            })
            .await
            .map_err(|_| {
                ProjectMutationWriteError::Runtime(RuntimeError::EffectOutcomeUncertain)
            })?;
        }

        Ok(Some(ProjectMutationWriteResult {
            path,
            new_hash,
            undo_unavailable: !capture.snapshot_available || capture.undo_unavailable_on_install,
        }))
    }

    async fn discard_capture_if_new(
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
        let seat = context.fence().seat;
        let tool_round = context.tool_round;
        let path = path.clone();
        let fence = context.fence();
        let _ = self
            .store_call(move |store| {
                store.discard_project_mutation_capture(project, run, seat, tool_round, &path, fence)
            })
            .await;
    }
}

pub(crate) fn project_write_outcome(result: &ProjectMutationWriteResult) -> hull_core::ToolOutcome {
    hull_core::ToolOutcome::Success {
        content: vec![hull_core::ContentBlock::Text {
            text: if result.undo_unavailable {
                format!(
                    "installed {} {}; undo is unavailable for this tool round because a complete before-image was not retained",
                    result.path, result.new_hash
                )
            } else {
                format!("installed {} {}", result.path, result.new_hash)
            },
        }],
    }
}
