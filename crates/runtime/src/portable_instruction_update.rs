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

pub(super) async fn update(
    runtime: &Runtime,
    project: ProjectId,
    root: PathBuf,
    mutation: &ProjectMutationContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    let run = &mutation.run;
    let seat = run.owner;
    let validated =
        match validate_update(runtime, project, mutation, call, cancellation.clone()).await {
            Ok(validated) => validated,
            Err(outcome) => return outcome,
        };
    let mutation_lock = runtime.inner.project_mutation_lock.clone();
    let source_path = validated.expected_source.source.path.clone();
    let run_id = run.run;
    let tool_round = mutation.tool_round;
    project_edit::invalidate_read(runtime, project, seat, run_id, source_path.as_str());
    let result = crate::store_workers::call(&runtime.inner.store_workers, runtime.inner.store.clone(), move |store| {
            let _mutation = mutation_lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if cancellation.is_cancelled() {
                return Ok(ToolOutcome::Error {
                    code: "outcome_unknown".into(),
                    message: "seat instruction update was admitted but did not start".into(),
                });
            }
            let capture = match store.capture_project_mutation_before(
                root.clone(), project, run_id, seat, tool_round, &source_path,
            ) {
                Ok(capture) => capture,
                Err(_) => return Ok(project_edit::error(
                    "update_failed", "seat instruction update could not start",
                )),
            };
            let discard = || {
                if capture.newly_captured
                    && store.discard_project_mutation_capture(
                        project, run_id, seat, tool_round, source_path.as_str(),
                    ).is_err()
                {
                    tracing::warn!(%project, run = %run_id, "could not discard project mutation capture");
                }
            };
            if capture.observed_hash.as_ref() != Some(&validated.expected_source.source.content_hash) {
                discard();
                return Ok(project_edit::error(
                    "source_revision_changed", "seat instructions changed before the update could start; read them again",
                ));
            }
            if cancellation.is_cancelled() {
                discard();
                return Ok(ToolOutcome::Error {
                    code: "outcome_unknown".into(),
                    message: "seat instruction update was admitted but did not start".into(),
                });
            }
            let input = ReplaceLeadSeatInstruction {
                project_root: root,
                project,
                run: run_id,
                expected_source: validated.expected_source,
                before_bytes: validated.before_bytes,
                bytes: validated.instructions.into_bytes(),
                owner: seat,
                tool_round,
                snapshot_available: capture.snapshot_available,
            };
            Ok(match store.replace_lead_seat_instruction(input) {
                Ok(after_hash) => ToolOutcome::Success {
                    content: vec![ContentBlock::Text {
                        text: format!("updated lead seat instructions at {source_path} to revision {after_hash}; undo is unavailable for this tool round"),
                    }],
                },
                Err(hull_store::StoreError::SourceRevisionChanged) => {
                    discard();
                    project_edit::error("source_revision_changed", "seat instruction source changed before installation; newer workspace intent was preserved")
                }
                Err(_) => ToolOutcome::Error {
                    code: "outcome_unknown".into(),
                    message: "seat instruction update may have been installed; read the file before retrying".into(),
                },
            })
        })
        .await;
    result.unwrap_or_else(|_| ToolOutcome::Error {
        code: "outcome_unknown".into(),
        message: "seat instruction update may have been installed; read the file before retrying"
            .into(),
    })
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
        Ok(sources) if !sources.is_empty() => sources,
        Ok(_) => {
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
