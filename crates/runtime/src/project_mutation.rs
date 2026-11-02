use crate::{Runtime, RuntimeError, project_operation::ProjectOperationOwner};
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
    pub(crate) operation_owner: ProjectOperationOwner,
}

pub(crate) struct ProjectMutationWriteResult {
    pub(crate) record: StagedWriteRecord,
    pub(crate) undo_unavailable: bool,
}

struct StagedProjectWriteInput {
    project: ProjectId,
    root: PathBuf,
    mutation: ProjectMutationContext,
    path: ProjectRelativePath,
    expected_hash: Option<ContentHash>,
    bytes: Vec<u8>,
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
        operation_owner: ProjectOperationOwner,
    ) -> Option<Self> {
        (tool_round > 0).then(|| {
            let operation = operation_owner.reference();
            Self {
                run,
                tool_round,
                operation,
                operation_owner,
            }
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
    ) -> Result<Option<ProjectMutationWriteResult>, RuntimeError> {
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
        let mut input = StagedProjectWriteInput {
            project,
            root,
            mutation: context.clone(),
            path,
            expected_hash: capture.observed_hash.clone(),
            bytes,
        };
        let prepared = self
            .prepare_staged_project_write(&mut input, &capture)
            .await?;
        if cancellation.is_cancelled() {
            return Err(RuntimeError::EffectOutcomeUncertain);
        }
        let StagedProjectWriteInput {
            project,
            root,
            mutation,
            path,
            ..
        } = input;
        self.install_project_write_for_turn(PreparedProjectWriteInstall {
            project,
            root,
            context: mutation,
            path,
            capture,
            prepared,
        })
        .await
    }

    async fn prepare_staged_project_write(
        &self,
        input: &mut StagedProjectWriteInput,
        capture: &ProjectMutationCapture,
    ) -> Result<FileWriteReceipt, RuntimeError> {
        let command_id = hull_core::CommandId::new();
        let root = input.root.clone();
        let path = input.path.clone();
        let bytes = std::mem::take(&mut input.bytes);
        let project = input.project;
        let run = input.mutation.run.run;
        let fence = input.mutation.fence();
        let operation = input.mutation.operation.clone();
        let tool_round = input.mutation.tool_round;
        let expected_hash = input.expected_hash.clone();
        let prepared = if capture.undo_unavailable_on_install {
            self.store_call(move |store| {
                store.prepare_staged_write_for_mutation_round(
                    command_id,
                    root,
                    project,
                    run,
                    path,
                    expected_hash,
                    &bytes,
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
                    root,
                    project,
                    run,
                    path,
                    expected_hash,
                    &bytes,
                    fence,
                    &operation,
                )
            })
            .await
        };
        match prepared {
            Ok(prepared) => Ok(prepared),
            Err(error) => {
                self.discard_capture_if_new(
                    input.project,
                    &input.mutation,
                    &input.path,
                    capture.newly_captured,
                )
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
