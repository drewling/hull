use crate::{ProjectMutationContext, Runtime, RuntimeError, project_edit};
use hull_core::{ContentBlock, ProjectId, ProjectRelativePath, ToolCall, ToolOutcome};
use hull_store::{
    FileWriteReceipt, PortableDefinitionEntity, PortableSourceReference,
    PrepareLeadSeatInstructionWrite, ProjectMutationCapture,
};
use std::path::{Path, PathBuf};
use tokio_util::sync::CancellationToken;

const MAX_INSTRUCTION_BYTES: usize = crate::MAX_PROJECT_FILE_BYTES;

struct ValidatedInstructionUpdate {
    instructions: String,
    expected_source: PortableSourceReference,
}

struct StagedInstructionUpdate {
    write: FileWriteReceipt,
    capture: ProjectMutationCapture,
    source_path: ProjectRelativePath,
}

async fn discard_capture_if_new(
    runtime: &Runtime,
    project: ProjectId,
    mutation: &ProjectMutationContext,
    path: &hull_core::ProjectRelativePath,
    newly_captured: bool,
) {
    if !newly_captured {
        return;
    }
    let run = mutation.run.run;
    let seat = mutation.run.owner.seat;
    let tool_round = mutation.tool_round;
    let path = path.clone();
    let fence = mutation.run.owner;
    let _ = runtime
        .store_call(move |store| {
            store.discard_project_mutation_capture(project, run, seat, tool_round, &path, fence)
        })
        .await;
}

pub(super) async fn update(
    runtime: &Runtime,
    project: ProjectId,
    root: PathBuf,
    mutation: &ProjectMutationContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    let run = &mutation.run;
    let seat = run.owner.seat;
    let validated = match validate_update(runtime, project, mutation, call, cancellation).await {
        Ok(validated) => validated,
        Err(outcome) => return outcome,
    };
    let staged = match stage_update(runtime, project, &root, mutation, validated).await {
        Ok(staged) => staged,
        Err(outcome) => return outcome,
    };
    let StagedInstructionUpdate {
        write,
        capture,
        source_path,
    } = staged;
    let command_id = write.command_id;
    let newly_captured = capture.newly_captured;

    let install_operation = mutation.operation.clone();
    let install_root = root;
    let fence = run.owner;
    let installed = runtime
        .store_call(move |store| {
            store.install_staged_write(install_root, command_id, fence, &install_operation)
        })
        .await;
    match installed {
        Ok(record) if record.status == hull_core::FileWriteStatus::Installed => {
            project_edit::invalidate_read(runtime, project, seat, run.run, record.path.as_str());
            ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: format!(
                        "updated lead seat instructions at {} to revision {}; undo is unavailable for this tool round",
                        record.path, record.new_hash
                    ),
                }],
            }
        }
        Ok(_) => {
            discard_capture_if_new(runtime, project, mutation, &source_path, newly_captured).await;
            project_edit::invalidate_read(runtime, project, seat, run.run, source_path.as_str());
            project_edit::error(
                "source_revision_changed",
                "seat instruction source changed before installation; newer workspace intent was preserved",
            )
        }
        Err(_) => ToolOutcome::Unknown {
            reason: "seat instruction write requires staged-write recovery".into(),
        },
    }
}

async fn validate_update(
    runtime: &Runtime,
    project: ProjectId,
    mutation: &ProjectMutationContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> Result<ValidatedInstructionUpdate, ToolOutcome> {
    let run = &mutation.run;
    let seat = run.owner.seat;
    if project != run.scope.project() {
        return Err(project_edit::error(
            "project_mismatch",
            "seat instructions are outside the authorized project",
        ));
    }
    if cancellation.is_cancelled() {
        return Err(ToolOutcome::Unknown {
            reason: "seat instruction update was admitted but did not start".into(),
        });
    }

    let Some(instructions) = call
        .arguments()
        .get("instructions")
        .and_then(serde_json::Value::as_str)
    else {
        return Err(project_edit::error(
            "invalid_instructions",
            "instructions must be text",
        ));
    };
    if instructions.len() > MAX_INSTRUCTION_BYTES {
        return Err(project_edit::error(
            "instructions_too_large",
            "seat instructions exceed the project file limit",
        ));
    }
    let sources = match runtime
        .store_call(move |store| store.portable_project_definition_sources(project))
        .await
    {
        Ok(Some(sources)) => sources,
        Ok(None) => {
            return Err(project_edit::error(
                "instructions_unavailable",
                "this project has no imported portable seat instructions",
            ));
        }
        Err(_) => {
            return Err(project_edit::error(
                "instructions_unavailable",
                "seat instructions could not be loaded",
            ));
        }
    };
    let Some(expected_source) = sources
        .references
        .into_iter()
        .find(|reference| reference.entity == PortableDefinitionEntity::Seat(seat))
    else {
        return Err(project_edit::error(
            "instructions_unavailable",
            "the lead seat has no existing portable instruction file",
        ));
    };
    let Some(read_hash) = project_edit::take_read_hash(
        runtime,
        project,
        seat,
        run.run,
        mutation.tool_round,
        expected_source.source.path.as_str(),
    ) else {
        return Err(project_edit::error(
            "read_required",
            "read the lead seat instruction file immediately before updating it",
        ));
    };
    if read_hash != expected_source.source.content_hash {
        return Err(project_edit::error(
            "source_revision_changed",
            "seat instructions changed since they were read; read the file again",
        ));
    }

    match runtime.portable_seat_instructions(project, seat).await {
        Ok(Some((current_source, _))) if current_source == expected_source.source => {}
        _ => {
            return Err(project_edit::error(
                "source_revision_changed",
                "seat instruction source changed before the update; read it again",
            ));
        }
    }

    Ok(ValidatedInstructionUpdate {
        instructions: instructions.to_owned(),
        expected_source,
    })
}

async fn capture_instruction_before(
    runtime: &Runtime,
    project: ProjectId,
    root: &Path,
    mutation: &ProjectMutationContext,
    expected_source: &PortableSourceReference,
    source_path: &ProjectRelativePath,
) -> Result<ProjectMutationCapture, ToolOutcome> {
    let run = &mutation.run;
    let seat = run.owner.seat;
    let capture = runtime
        .store_call({
            let root = root.to_path_buf();
            let path = source_path.clone();
            let run_id = run.run;
            let fence = run.owner;
            let tool_round = mutation.tool_round;
            move |store| {
                store.capture_project_mutation_before(
                    root, project, run_id, seat, tool_round, &path, fence,
                )
            }
        })
        .await;
    match capture {
        Ok(capture)
            if capture.observed_hash.as_ref() == Some(&expected_source.source.content_hash) =>
        {
            Ok(capture)
        }
        Ok(capture) => {
            discard_capture_if_new(
                runtime,
                project,
                mutation,
                source_path,
                capture.newly_captured,
            )
            .await;
            Err(project_edit::error(
                "source_revision_changed",
                "seat instructions changed before the update could be staged; read them again",
            ))
        }
        Err(_) => Err(project_edit::error(
            "update_failed",
            "seat instruction update could not be staged",
        )),
    }
}

async fn stage_update(
    runtime: &Runtime,
    project: ProjectId,
    root: &Path,
    mutation: &ProjectMutationContext,
    validated: ValidatedInstructionUpdate,
) -> Result<StagedInstructionUpdate, ToolOutcome> {
    let run = &mutation.run;
    let source_path = validated.expected_source.source.path.clone();
    let capture = capture_instruction_before(
        runtime,
        project,
        root,
        mutation,
        &validated.expected_source,
        &source_path,
    )
    .await?;
    let expected_source_path = source_path.clone();
    let operation = mutation.operation.clone();
    let write = match runtime
        .store_call({
            let root = root.to_path_buf();
            let bytes = validated.instructions.into_bytes();
            let expected_source = validated.expected_source;
            let fence = run.owner;
            let run_id = run.run;
            let tool_round = mutation.tool_round;
            move |store| {
                store.prepare_lead_seat_instruction_write(
                    PrepareLeadSeatInstructionWrite {
                        command_id: hull_core::CommandId::new(),
                        project,
                        run: run_id,
                        project_root: root,
                        expected_source,
                        bytes,
                        fence,
                        tool_round: Some(tool_round),
                    },
                    &operation,
                )
            }
        })
        .await
    {
        Ok(write) => write,
        Err(RuntimeError::Store(hull_store::StoreError::SourceRevisionChanged)) => {
            discard_capture_if_new(
                runtime,
                project,
                mutation,
                &expected_source_path,
                capture.newly_captured,
            )
            .await;
            return Err(project_edit::error(
                "source_revision_changed",
                "seat instructions changed before the update could be staged; read them again",
            ));
        }
        Err(_) => {
            discard_capture_if_new(
                runtime,
                project,
                mutation,
                &expected_source_path,
                capture.newly_captured,
            )
            .await;
            return Err(project_edit::error(
                "update_failed",
                "seat instruction update could not be staged",
            ));
        }
    };
    Ok(StagedInstructionUpdate {
        write,
        capture,
        source_path: expected_source_path,
    })
}
