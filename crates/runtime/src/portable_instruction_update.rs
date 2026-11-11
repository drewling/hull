use crate::{ProjectMutationContext, Runtime, RuntimeError, project_edit};
use hull_core::{ContentBlock, ProjectId, ProjectRelativePath, ToolCall, ToolOutcome};
use hull_store::{
    PortableDefinitionEntity, PortableSourceReference, ProjectMutationCapture,
    ReplaceLeadSeatInstruction,
};
use std::path::{Path, PathBuf};
use tokio_util::sync::CancellationToken;

struct ValidatedInstructionUpdate {
    instructions: String,
    before_bytes: Vec<u8>,
    expected_source: PortableSourceReference,
}

pub(super) async fn update(
    runtime: &Runtime,
    project: ProjectId,
    root: PathBuf,
    mutation: &ProjectMutationContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if mutation.run.project() != Some(project) {
        return project_edit::error(
            "project_mismatch",
            "seat instructions are outside the authorized project",
        );
    }
    let _admission = runtime.project_write_lock(project).await;
    let run = &mutation.run;
    let seat = run.owner;
    let validated =
        match validate_update(runtime, &root, mutation, call, cancellation.clone()).await {
            Ok(validated) => validated,
            Err(outcome) => return outcome,
        };
    let source_path = validated.expected_source.source.path.clone();
    let capture = match capture_instruction_before(
        runtime,
        project,
        &root,
        mutation,
        &validated.expected_source,
        &source_path,
    )
    .await
    {
        Ok(capture) => capture,
        Err(outcome) => return outcome,
    };
    if cancellation.is_cancelled() {
        runtime
            .discard_capture_if_new(project, mutation, &source_path, capture.newly_captured)
            .await;
        return ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: "seat instruction update was admitted but did not start".into(),
        };
    }

    let result = runtime
        .store_call({
            let input = ReplaceLeadSeatInstruction {
                project_root: root.clone(),
                project,
                run: run.run,
                expected_source: validated.expected_source,
                before_bytes: validated.before_bytes,
                bytes: validated.instructions.into_bytes(),
                owner: run.owner,
                tool_round: mutation.tool_round,
                snapshot_available: capture.snapshot_available,
            };
            move |store| store.replace_lead_seat_instruction(input)
        })
        .await;
    match result {
        Ok(after_hash) => {
            project_edit::record_read(runtime, seat, &root, &source_path, after_hash.clone());
            ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: format!(
                        "updated lead seat instructions at {source_path} to revision {after_hash}; undo is unavailable for this tool round"
                    ),
                }],
            }
        }
        Err(RuntimeError::Store(hull_store::StoreError::SourceRevisionChanged)) => {
            runtime
                .discard_capture_if_new(project, mutation, &source_path, capture.newly_captured)
                .await;
            project_edit::invalidate_read(runtime, seat, &root, source_path.as_str());
            project_edit::error(
                "source_revision_changed",
                "seat instruction source changed before installation; newer workspace intent was preserved",
            )
        }
        Err(_) => {
            project_edit::invalidate_read(runtime, seat, &root, source_path.as_str());
            ToolOutcome::Error {
                code: "outcome_unknown".into(),
                message:
                    "seat instruction update may have been installed; read the file before retrying"
                        .into(),
            }
        }
    }
}

async fn validate_update(
    runtime: &Runtime,
    root: &Path,
    mutation: &ProjectMutationContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> Result<ValidatedInstructionUpdate, ToolOutcome> {
    let run = &mutation.run;
    let seat = run.owner;
    let Some(project) = run.project() else {
        return Err(project_edit::error(
            "project_mismatch",
            "seat instructions are outside the authorized project",
        ));
    };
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
    let Some(read_hash) =
        project_edit::read_hash(runtime, seat, root, expected_source.source.path.as_str())
    else {
        return Err(project_edit::error(
            "read_required",
            "read the lead seat instruction file before updating it",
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

async fn capture_instruction_before(
    runtime: &Runtime,
    project: ProjectId,
    root: &Path,
    mutation: &ProjectMutationContext,
    expected_source: &PortableSourceReference,
    source_path: &ProjectRelativePath,
) -> Result<ProjectMutationCapture, ToolOutcome> {
    let run = &mutation.run;
    let seat = run.owner;
    let capture = runtime
        .store_call({
            let root = root.to_path_buf();
            let path = source_path.clone();
            let run_id = run.run;
            let tool_round = mutation.tool_round;
            move |store| {
                store
                    .capture_project_mutation_before(root, project, run_id, seat, tool_round, &path)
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
            runtime
                .discard_capture_if_new(project, mutation, source_path, capture.newly_captured)
                .await;
            Err(project_edit::error(
                "source_revision_changed",
                "seat instructions changed before the update could start; read them again",
            ))
        }
        Err(_) => Err(project_edit::error(
            "update_failed",
            "seat instruction update could not start",
        )),
    }
}
