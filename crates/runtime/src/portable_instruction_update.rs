use crate::{ProjectMutationContext, Runtime, project_edit};
use hull_core::{ContentBlock, ProjectId, ToolCall, ToolOutcome};
use hull_store::{PortableDefinitionEntity, PortableSourceReference, ReplaceLeadSeatInstruction};
use std::path::PathBuf;
use tokio_util::sync::CancellationToken;

struct ValidatedInstructionUpdate {
    instructions: String,
    before_bytes: Vec<u8>,
    expected_source: PortableSourceReference,
}

enum InstructionInstall {
    Installed(hull_core::ContentHash),
    SourceChanged,
    Cancelled,
    FailedBeforeInstall,
    Unknown,
}

#[expect(
    clippy::too_many_lines,
    reason = "Keeps installation and metadata finalization under the surviving Store worker lock"
)]
pub(super) async fn update(
    runtime: &Runtime,
    project: ProjectId,
    root: PathBuf,
    mutation: &ProjectMutationContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    let admission = runtime.project_write_lock(project).await;
    let run = &mutation.run;
    let seat = run.owner;
    let validated =
        match validate_update(runtime, project, mutation, call, cancellation.clone()).await {
            Ok(validated) => validated,
            Err(outcome) => return outcome,
        };
    let source_path = validated.expected_source.source.path.clone();
    let run_id = run.run;
    let tool_round = mutation.tool_round;
    let expected_source = validated.expected_source;
    let before_bytes = validated.before_bytes;
    let bytes = validated.instructions.into_bytes();
    let cancellation_for_install = cancellation.clone();
    let result = runtime
        .store_call({
            let source_path = source_path.clone();
            move |store| {
                let _admission = admission;
                let capture = match store.capture_project_mutation_before(
                    &root,
                    project,
                    run_id,
                    seat,
                    tool_round,
                    &source_path,
                ) {
                    Ok(capture)
                        if capture.observed_hash.as_ref()
                            == Some(&expected_source.source.content_hash) =>
                    {
                        capture
                    }
                    Ok(capture) => {
                        if capture.newly_captured
 && let Err(error) = store.discard_project_mutation_capture(
                                project,
                                run_id,
                                seat,
                                tool_round,
                                &source_path,
                            ) {
tracing::warn!(%error, "Failed to discard unused project mutation capture");
}
                        return Ok(InstructionInstall::SourceChanged);
                    }
                    Err(_) => return Ok(InstructionInstall::FailedBeforeInstall),
                };
                if cancellation_for_install.is_cancelled() {
                    if capture.newly_captured
 && let Err(error) = store.discard_project_mutation_capture(
                            project,
                            run_id,
                            seat,
                            tool_round,
                            &source_path,
                        ) {
tracing::warn!(%error, "Failed to discard unused project mutation capture");
}
                    return Ok(InstructionInstall::Cancelled);
                }
                let input = ReplaceLeadSeatInstruction {
                    project_root: root,
                    project,
                    run: run_id,
                    expected_source,
                    before_bytes,
                    bytes,
                    owner: seat,
                    tool_round,
                    snapshot_available: capture.snapshot_available,
                };
                match store.replace_lead_seat_instruction(input) {
                    Ok(after_hash) => Ok(InstructionInstall::Installed(after_hash)),
                    Err(hull_store::StoreError::SourceRevisionChanged) => {
                        if capture.newly_captured
 && let Err(error) = store.discard_project_mutation_capture(
                                project,
                                run_id,
                                seat,
                                tool_round,
                                &source_path,
                            ) {
tracing::warn!(%error, "Failed to discard unused project mutation capture");
}
                        Ok(InstructionInstall::SourceChanged)
                    }
                    Err(_) => Ok(InstructionInstall::Unknown),
                }
            }
        })
        .await;
    match result {
        Ok(InstructionInstall::Installed(after_hash)) => {
            project_edit::invalidate_read(runtime, project, seat, run.run, source_path.as_str());
            ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: format!(
                        "updated lead seat instructions at {source_path} to revision {after_hash}; undo is unavailable for this tool round"
                    ),
                }],
            }
        }
        Ok(InstructionInstall::SourceChanged) => {
            project_edit::invalidate_read(runtime, project, seat, run.run, source_path.as_str());
            project_edit::error(
                "source_revision_changed",
                "seat instruction source changed before installation; newer workspace intent was preserved",
            )
        }
        Ok(InstructionInstall::Cancelled) => ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: "seat instruction update was admitted but did not start".into(),
        },
        Ok(InstructionInstall::FailedBeforeInstall) => {
            project_edit::error("update_failed", "seat instruction update could not start")
        }
        Ok(InstructionInstall::Unknown) | Err(_) => ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message:
                "seat instruction update may have been installed; read the file before retrying"
                    .into(),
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
    let seat = run.owner;
    if Some(project) != run.project() {
        return Err(project_edit::error(
            "project_mismatch",
            "seat instructions are outside the authorized project",
        ));
    }
    if cancellation.is_cancelled() {
        return Err(ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: "seat instruction update was admitted but did not start".into(),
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
    if instructions.len() > crate::MAX_PROJECT_FILE_BYTES {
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

    let (current_source, before_instructions) = match runtime
        .portable_seat_instructions(project, seat)
        .await
    {
        Ok(Some((current_source, instructions))) if current_source == expected_source.source => {
            (current_source, instructions)
        }
        _ => {
            return Err(project_edit::error(
                "source_revision_changed",
                "seat instruction source changed before the update; read it again",
            ));
        }
    };
    debug_assert_eq!(current_source, expected_source.source);

    Ok(ValidatedInstructionUpdate {
        instructions: instructions.to_owned(),
        before_bytes: before_instructions.into_bytes(),
        expected_source,
    })
}
