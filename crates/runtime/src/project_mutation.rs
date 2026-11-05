use crate::{Runtime, RuntimeError};
use hull_core::{
    ContentBlock, ContentHash, OwnerFence, ProjectId, ProjectRelativePath, RunContext, ToolOutcome,
};
use hull_store::{FileWriteReceipt, ProjectMutationCapture, StagedWriteRecord};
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
    pub(crate) record: StagedWriteRecord,
    pub(crate) undo_unavailable: bool,
}

struct StagedProjectWriteInput<R> {
    project: ProjectId,
    root: PathBuf,
    mutation: ProjectMutationContext,
    path: ProjectRelativePath,
    expected_hash: Option<ContentHash>,
    after: R,
}

struct PreparedProjectWriteInstall {
    project: ProjectId,
    root: PathBuf,
    context: ProjectMutationContext,
    path: ProjectRelativePath,
    capture: ProjectMutationCapture,
    prepared: FileWriteReceipt,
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
    /// Captures this round's first before-image, then installs the project file through Store's
    /// durable staged-write protocol. Repeated writes to one path retain the original before-image.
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
    ) -> Result<Option<ProjectMutationWriteResult>, RuntimeError> {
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

    /// Captures and installs a project mutation from a seekable output without materializing the
    /// after-image in memory. It shares the ordinary single-file capture, conflict, and recovery
    /// path with byte-backed project writes.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn write_project_file_from_reader_for_turn<R>(
        &self,
        project: ProjectId,
        root: PathBuf,
        context: &ProjectMutationContext,
        path: ProjectRelativePath,
        expected_hash: Option<ContentHash>,
        after: R,
        cancellation: CancellationToken,
    ) -> Result<Option<ProjectMutationWriteResult>, RuntimeError>
    where
        R: Read + Seek + Send + 'static,
    {
        let _admission = self.project_write_admission_gate(project).await;
        if cancellation.is_cancelled() {
            return Err(RuntimeError::Provider(
                hull_providers::ProviderError::Cancelled,
            ));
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

        // Even calls without an explicit expected hash use the observed hash. This makes the
        // before-image and the installed write refer to the same file version.
        if expected_hash
            .as_ref()
            .is_some_and(|expected| Some(expected) != capture.observed_hash.as_ref())
        {
            self.discard_capture_if_new(project, context, &path, capture.newly_captured)
                .await;
            return Ok(None);
        }
        let input = StagedProjectWriteInput {
            project,
            root,
            mutation: context.clone(),
            path,
            expected_hash: capture.observed_hash.clone(),
            after,
        };
        let prepared = self.prepare_staged_project_write(input, capture).await?;
        if cancellation.is_cancelled() {
            return Err(RuntimeError::EffectOutcomeUncertain);
        }
        self.install_project_write_for_turn(prepared).await
    }

    async fn prepare_staged_project_write<R>(
        &self,
        input: StagedProjectWriteInput<R>,
        capture: ProjectMutationCapture,
    ) -> Result<PreparedProjectWriteInstall, RuntimeError>
    where
        R: Read + Seek + Send + 'static,
    {
        let StagedProjectWriteInput {
            project,
            root,
            mutation,
            path,
            expected_hash,
            after,
        } = input;
        let command_id = hull_core::CommandId::new();
        let run = mutation.run.run;
        let fence = mutation.fence();
        let tool_round = mutation.tool_round;
        let store_root = root.clone();
        let store_path = path.clone();
        let prepared = if capture.undo_unavailable_on_install {
            self.store_call(move |store| {
                store.prepare_staged_write_for_mutation_round_from_reader(
                    command_id,
                    store_root,
                    project,
                    run,
                    store_path,
                    expected_hash,
                    after,
                    fence,
                    tool_round,
                )
            })
            .await
        } else {
            self.store_call(move |store| {
                store.prepare_staged_write_from_reader(
                    command_id,
                    store_root,
                    project,
                    run,
                    store_path,
                    expected_hash,
                    after,
                    fence,
                )
            })
            .await
        };
        match prepared {
            Ok(prepared) => Ok(PreparedProjectWriteInstall {
                project,
                root,
                context: mutation,
                path,
                capture,
                prepared,
            }),
            Err(error) => {
                self.discard_capture_if_new(project, &mutation, &path, capture.newly_captured)
                    .await;
                Err(error)
            }
        }
    }

    async fn install_project_write_for_turn(
        &self,
        input: PreparedProjectWriteInstall,
    ) -> Result<Option<ProjectMutationWriteResult>, RuntimeError> {
        let PreparedProjectWriteInstall {
            project,
            root,
            context,
            path,
            capture,
            prepared,
        } = input;
        let run = context.run.run;
        let fence = context.fence();
        let seat = fence.seat;
        let tool_round = context.tool_round;
        let installed = self
            .store_call(move |store| store.install_staged_write(root, prepared.command_id, fence))
            .await;
        match installed {
            Ok(record) if record.status == hull_core::FileWriteStatus::Installed => {
                let completed_path = record.path.clone();
                let after_hash = record.new_hash.clone();
                if capture.snapshot_available {
                    self.store_call(move |store| {
                        store.complete_project_mutation_snapshot(
                            project,
                            run,
                            seat,
                            tool_round,
                            &completed_path,
                            &after_hash,
                            fence,
                        )
                    })
                    .await
                    .map_err(|_| RuntimeError::EffectOutcomeUncertain)?;
                }
                Ok(Some(ProjectMutationWriteResult {
                    record,
                    undo_unavailable: !capture.snapshot_available
                        || capture.undo_unavailable_on_install,
                }))
            }
            Ok(record) => {
                self.discard_capture_if_new(project, &context, &path, capture.newly_captured)
                    .await;
                Ok(Some(ProjectMutationWriteResult {
                    record,
                    undo_unavailable: false,
                }))
            }
            Err(_) => Err(RuntimeError::EffectOutcomeUncertain),
        }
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

pub(crate) fn staged_write_outcome(result: &ProjectMutationWriteResult) -> ToolOutcome {
    let record = &result.record;
    match record.status {
        hull_core::FileWriteStatus::Installed => ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: if result.undo_unavailable {
                    format!(
                        "installed {} {}; undo is unavailable for this tool round because a complete before-image was not retained",
                        record.path, record.new_hash
                    )
                } else {
                    format!("installed {} {}", record.path, record.new_hash)
                },
            }],
        },
        hull_core::FileWriteStatus::Conflict => ToolOutcome::Error {
            code: "write_conflict".into(),
            message: "project file changed before the write could be installed".into(),
        },
        _ => ToolOutcome::Error {
            code: "write_stage_invalid".into(),
            message: "project write stage is unavailable or corrupt".into(),
        },
    }
}
