//! Durable, display-only instruction warnings, committed before model dispatch.

use super::{MAX_INSTRUCTION_BYTES, PromptContextLayer, PromptLayerKind};
use crate::{Runtime, RuntimeError, generation_activation::GenerationActivation};
use hull_core::{ContentBlock, Message, MessageId, Role};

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
    let filename = layer
        .source
        .as_deref()
        .and_then(std::path::Path::file_name)
        .map_or_else(
            || "instruction source".into(),
            |name| name.to_string_lossy(),
        );
    format!(
        "{WARNING_PREFIX}{label} ({filename}) was truncated at the combined 32 KiB ({MAX_INSTRUCTION_BYTES}-byte) instruction budget. Generation uses only the retained UTF-8 prefix. Shorten the instruction files to include omitted content."
    )
}

pub(crate) fn is_instruction_warning(message: &Message) -> bool {
    message.role() == Role::System
        && matches!(message.content(), [ContentBlock::Text { text }] if text.starts_with(WARNING_PREFIX))
}

pub(crate) async fn prepare_generation_instructions(
    runtime: &Runtime,
    activation: &mut GenerationActivation,
) -> Result<Vec<Message>, RuntimeError> {
    let (messages, warnings) = if let Some(scope) = activation.scope {
        runtime
            .prompt_instruction_messages(scope.project(), activation.context.owner, true)
            .await?
    } else {
        let data_dir = runtime.global_instructions_dir();
        let instructions =
            super::load_prompt_instructions(None, None, data_dir.as_deref(), None).await?;
        let warnings = instructions
            .layers
            .iter()
            .filter(|layer| layer.truncated)
            .map(truncation_warning)
            .collect();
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
        (super::system_messages(&layers), warnings)
    };
    for text in warnings {
        if activation.transcript_history.iter().any(|message| {
            is_instruction_warning(message)
                && matches!(message.content(), [ContentBlock::Text { text: prior }] if prior == &text)
        }) {
            continue;
        }
        let message = Message::new(
            MessageId::new(),
            Role::System,
            vec![ContentBlock::Text { text }],
        );
        let sequence = activation.prior_transcript_sequence.saturating_add(1);
        runtime
            .persist_transcript(activation.context.run, activation.attempt, message.clone())
            .await?;
        activation.prior_transcript_sequence = sequence;
        activation.transcript_history.push(message);
    }
    Ok(messages)
}
