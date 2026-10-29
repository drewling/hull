use crate::{Runtime, RuntimeError};
use hull_core::{
    ContentBlock, ContentHash, OwnerFence, ProjectId, ProjectRelativePath, RunContext, ToolOutcome,
};
use hull_store::{
    FileWriteReceipt, ProjectMutationCapture, ProjectOperationRef, StagedWriteRecord,
};
use std::path::PathBuf;
use tokio_util::sync::CancellationToken;

/// Dispatch-authored identity for one tool round that may mutate project files.
///
/// This stays internal so tool implementations cannot forge an owner fence or round from input.
#[derive(Clone)]
pub(crate) struct ProjectMutationContext {
    pub(crate) run: RunContext,
    pub(crate) tool_round: u64,
    pub(crate) operation: ProjectOperationRef,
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
    pub(crate) fn new(
        run: RunContext,
        tool_round: u64,
        operation: ProjectOperationRef,
    ) -> Option<Self> {
        (tool_round > 0).then_some(Self {
            run,
            tool_round,
            operation,
        })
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
    ) -> Result<Option<StagedWriteRecord>, RuntimeError> {
        if cancellation.is_cancelled() {
            return Err(RuntimeError::Provider(
                hull_providers::ProviderError::Cancelled,
            ));
        }
        let run = context.run.run;
        let fence = context.fence();
        let seat = fence.seat;
        let tool_round = context.tool_round;
        let operation = context.operation.clone();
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
        let install_expected_hash = capture.observed_hash.clone();
        let prepare_root = root.clone();
        let prepare_path = path.clone();
        let prepare_bytes = bytes.clone();
        let command_id = hull_core::CommandId::new();
        let prepared = if capture.undo_unavailable_on_install {
            self.store_call(move |store| {
                store.prepare_staged_write_for_mutation_round(
                    command_id,
                    prepare_root,
                    project,
                    run,
                    prepare_path,
                    install_expected_hash,
                    &prepare_bytes,
                    fence,
                    &operation,
                    tool_round,
                )
            })
            .await
        } else {
            self.store_call(move |store| {
                store.prepare_staged_write(
                    command_id,
                    prepare_root,
                    project,
                    run,
                    prepare_path,
                    install_expected_hash,
                    &prepare_bytes,
                    fence,
                    &operation,
                )
            })
            .await
        };
        let prepared = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                self.discard_capture_if_new(project, context, &path, capture.newly_captured)
                    .await;
                return Err(error);
            }
        };
        if cancellation.is_cancelled() {
            return Err(RuntimeError::EffectOutcomeUncertain);
        }

        self.install_project_write_for_turn(PreparedProjectWriteInstall {
            project,
            root,
            context: context.clone(),
            path,
            capture,
            prepared,
        })
        .await
    }

    async fn install_project_write_for_turn(
        &self,
        input: PreparedProjectWriteInstall,
    ) -> Result<Option<StagedWriteRecord>, RuntimeError> {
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
        let operation = context.operation.clone();
        let installed = self
            .store_call(move |store| {
                store.install_staged_write(root, prepared.command_id, fence, &operation)
            })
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
                Ok(Some(record))
            }
            Ok(record) => {
                self.discard_capture_if_new(project, &context, &path, capture.newly_captured)
                    .await;
                Ok(Some(record))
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

pub(crate) fn staged_write_outcome(record: &StagedWriteRecord) -> ToolOutcome {
    match record.status {
        hull_core::FileWriteStatus::Installed => ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: format!("installed {} {}", record.path, record.new_hash),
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
