//! Published context-window and output-token limits for Hull's canonical models.
//!
//! Checked 2026-10-26 against:
//! - `Anthropic`: <https://platform.claude.com/docs/en/models/overview>
//! - `OpenAI`: <https://developers.openai.com/api/docs/models>
//!
//! Unknown IDs deliberately return `None`. Callers that require a provider-mandated limit
//! must choose and document their own fallback rather than treating an unknown model as known.

/// The provider-published context and output limits for a canonical model ID.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ModelCapabilities {
    /// Maximum tokens available to the full conversation context.
    pub context_window_tokens: u32,
    /// Maximum tokens the model can emit in one response.
    pub max_output_tokens: u32,
}

const ANTHROPIC_CAPABILITIES: ModelCapabilities = ModelCapabilities {
    context_window_tokens: 1_000_000,
    max_output_tokens: 128_000,
};

const OPENAI_CAPABILITIES: ModelCapabilities = ModelCapabilities {
    context_window_tokens: 1_050_000,
    max_output_tokens: 128_000,
};

/// Returns published limits for the exact canonical `Route.model` ID.
#[must_use]
pub fn model_capabilities(model_id: &str) -> Option<ModelCapabilities> {
    match model_id {
        "claude-haiku-5-5" | "claude-sonnet-5-5" | "claude-opus-5-5" => {
            Some(ANTHROPIC_CAPABILITIES)
        }
        "gpt-6-luna" | "gpt-6-astra" | "gpt-6.1-sol" => Some(OPENAI_CAPABILITIES),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{ModelCapabilities, model_capabilities};

    #[test]
    fn every_canonical_hull_model_has_published_limits() {
        let anthropic = ModelCapabilities {
            context_window_tokens: 1_000_000,
            max_output_tokens: 128_000,
        };
        let openai = ModelCapabilities {
            context_window_tokens: 1_050_000,
            max_output_tokens: 128_000,
        };

        for model_id in ["claude-haiku-5-5", "claude-sonnet-5-5", "claude-opus-5-5"] {
            assert_eq!(model_capabilities(model_id), Some(anthropic), "{model_id}");
        }
        for model_id in ["gpt-6-luna", "gpt-6-astra", "gpt-6.1-sol"] {
            assert_eq!(model_capabilities(model_id), Some(openai), "{model_id}");
        }
    }

    #[test]
    fn unknown_models_do_not_claim_published_capabilities() {
        assert_eq!(model_capabilities("custom-model"), None);
    }
}
