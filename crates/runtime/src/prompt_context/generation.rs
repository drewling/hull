//! Durable, display-only instruction warnings, committed before model dispatch.

use super::{PromptContextLayer, PromptLayerKind};
use crate::{Runtime, RuntimeError, generation_activation::GenerationActivation};
use hull_core::{ContentBlock, Message, MessageDiagnostic, Role};

const WARNING_PREFIX: &str = "Hull instruction warning: ";

pub(super) fn truncation_warning(layer: &PromptContextLayer) -> String {
    let label = match layer.kind {
        PromptLayerKind::Seat | PromptLayerKind::SeatRole => "seat instructions",
        PromptLayerKind::GlobalInstructions => "global instructions",
        PromptLayerKind::ProjectInstructions => "project instructions",
        PromptLayerKind::Base => "base instructions",
        PromptLayerKind::Skills => "skills",
        PromptLayerKind::Environment => "environment",
    };
    let source = layer.source.as_deref().map_or_else(
        || "instruction source".into(),
        |path| path.display().to_string(),
    );
    format!(
        "{WARNING_PREFIX}{label} ({source}) was truncated at the combined 1 MiB instruction budget. Generation uses only the retained UTF-8 prefix. Shorten the instruction files to include omitted content."
    )
}

pub(crate) async fn prepare_generation_instructions(
    runtime: &Runtime,
    activation: &mut GenerationActivation,
) -> Result<Vec<PromptContextLayer>, RuntimeError> {
    let (layers, warnings) = if let Some(scope) = activation.scope {
        let instructions = runtime
            .project_instruction_layers(
                scope.project(),
                activation.context.owner,
                String::new(),
                None,
            )
            .await?;
        (instructions.layers, instructions.warnings)
    } else {
        let data_dir = runtime.global_instructions_dir();
        let instructions =
            super::load_prompt_instructions(None, None, data_dir.as_deref(), None).await?;
        let skill_index = runtime
            .skill_model_index(None)
            .await
            .filter(|value| !value.is_empty());
        let layers = super::ordered_layers(
            super::layer(PromptLayerKind::Base, None, String::new(), false),
            instructions.layers,
            skill_index,
            None,
        );
        (layers, instructions.warnings)
    };
    let truncated = layers
        .iter()
        .filter(|layer| layer.truncated)
        .map(truncation_warning);
    let left_out = warnings
        .into_iter()
        .map(|warning| format!("{WARNING_PREFIX}{warning}"));
    for text in truncated.chain(left_out).collect::<Vec<_>>() {
        if activation.transcript_history.iter().any(|message| {
            message.diagnostic() == Some(MessageDiagnostic::InstructionWarning)
                && matches!(message.content(), [ContentBlock::Text { text: prior }] if prior == &text)
        }) {
            continue;
        }
        let message = Message::from_text(Role::System, text)
            .with_diagnostic(MessageDiagnostic::InstructionWarning);
        runtime
            .persist_transcript(activation.context.run, activation.attempt, message.clone())
            .await?;
        activation.transcript_history.push(message);
    }
    Ok(layers)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn warning_names_the_full_instruction_source() {
        let layer = PromptContextLayer {
            kind: PromptLayerKind::ProjectInstructions,
            source: Some(PathBuf::from("/one/AGENTS.md")),
            content: String::new(),
            truncated: true,
            token_measurement: super::super::TokenMeasurement::Unavailable {
                reason: String::new(),
            },
        };

        assert!(truncation_warning(&layer).contains("/one/AGENTS.md"));
    }
}
