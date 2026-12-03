#[cfg(test)]
mod tests;

use std::collections::HashSet;

use reqwest::Client;
use serde_json::Value;
use tokio_util::sync::CancellationToken;
use url::Url;

use super::{Secret, shared};
use crate::{
    ModelListCompleteness, ProviderError, ProviderModel, ProviderModelList, ProviderModelPricing,
};

const MAX_CATALOG_PAGES: usize = 10_000;
pub(super) const MAX_CATALOG_BYTES: usize = 16 * 1024 * 1024;

pub(super) fn is_visible(model: &Value) -> bool {
    !model
        .get("visibility")
        .and_then(Value::as_str)
        .is_some_and(|visibility| {
            ["hide", "hidden", "none"]
                .iter()
                .any(|hidden| visibility.eq_ignore_ascii_case(hidden))
        })
}

pub(super) fn is_chat_model(id: &str) -> bool {
    const NON_CHAT: &[&str] = &[
        "embed",
        "embedding",
        "tts",
        "audio",
        "transcribe",
        "whisper",
        "image",
        "imagen",
        "imagine",
        "dall",
        "video",
        "veo",
        "sora",
        "moderation",
        "realtime",
        "aqa",
        "babbage",
        "davinci",
        "instruct",
        "search",
    ];
    !id.to_ascii_lowercase()
        .split(['-', '.', '_', ':', '/'])
        .any(|part| NON_CHAT.contains(&part))
}

fn unsafe_character(character: char) -> bool {
    character.is_control()
        || matches!(character, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

pub(super) fn parse_model(value: &Value) -> Result<ProviderModel, ProviderError> {
    let id = value
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty() && id.len() <= 512 && !id.chars().any(unsafe_character))
        .ok_or(ProviderError::Protocol)?;
    let display_name = value
        .get("display_name")
        .and_then(Value::as_str)
        .or_else(|| value.get("name").and_then(Value::as_str))
        .map(|name| {
            name.chars()
                .filter(|c| !unsafe_character(*c))
                .take(200)
                .collect::<String>()
        })
        .filter(|name| !name.trim().is_empty());
    let positive = |pointer: &str| {
        value
            .pointer(pointer)
            .and_then(Value::as_u64)
            .and_then(|number| u32::try_from(number).ok())
            .filter(|number| *number > 0)
    };
    let price = |key: &str| {
        value
            .get("pricing")
            .and_then(|pricing| pricing.get(key))
            .and_then(|value| match value {
                Value::String(text) => Some(text.clone()),
                Value::Number(number) if number.is_i64() || number.is_u64() => {
                    Some(number.to_string())
                }
                _ => None,
            })
            .filter(|text| {
                text.len() <= 64
                    && !text.starts_with('-')
                    && text.parse::<f64>().is_ok_and(|n| n.is_finite() && n >= 0.)
            })
    };
    let pricing = value
        .get("pricing")
        .filter(|value| value.is_object())
        .map(|_| ProviderModelPricing {
            input: price("prompt"),
            output: price("completion"),
            cache_read: price("input_cache_read"),
            cache_write: price("input_cache_write"),
        });
    Ok(ProviderModel {
        id: id.to_owned(),
        display_name,
        context_window_tokens: positive("/max_input_tokens")
            .or_else(|| positive("/top_provider/context_length"))
            .or_else(|| positive("/context_length"))
            .or_else(|| positive("/context_window")),
        max_output_tokens: positive("/max_tokens")
            .or_else(|| positive("/top_provider/max_completion_tokens")),
        pricing,
    })
}

pub(super) async fn list_compatible_models(
    client: &Client,
    base_url: &str,
    secret: Option<&Secret>,
    openrouter: bool,
    cancellation: &CancellationToken,
) -> Result<ProviderModelList, ProviderError> {
    let path = if openrouter { "models/user" } else { "models" };
    let endpoint = Url::parse(&format!("{}/{path}", base_url.trim_end_matches('/')))
        .map_err(|_| ProviderError::Protocol)?;
    let mut next = endpoint.clone();
    let mut visited = HashSet::new();
    let mut models = Vec::new();
    let mut bytes = 0_usize;
    let mut body_budget = MAX_CATALOG_BYTES;
    let mut expect_links = false;
    let mut expect_cursor = false;
    loop {
        bytes = bytes
            .checked_add(next.as_str().len())
            .ok_or(ProviderError::ModelCatalogLimit)?;
        if bytes > MAX_CATALOG_BYTES || visited.len() >= MAX_CATALOG_PAGES {
            return Err(ProviderError::ModelCatalogLimit);
        }
        if !visited.insert(next.clone()) {
            return Err(ProviderError::Protocol);
        }
        let mut request = client
            .get(next.clone())
            .timeout(std::time::Duration::from_secs(15));
        if let Some(secret) = secret {
            request = request.bearer_auth(secret.expose());
        }
        let response = shared::send_cancellable(request, cancellation).await?;
        let value = shared::response_json_with_budget(
            shared::checked_response(response, cancellation, secret.is_none()).await?,
            cancellation,
            &mut body_budget,
            || ProviderError::ModelCatalogLimit,
        )
        .await?;
        if (expect_links && value.get("links").is_none())
            || (expect_cursor && value.get("has_more").is_none())
        {
            return Err(ProviderError::Protocol);
        }
        let data = value
            .get("data")
            .and_then(Value::as_array)
            .ok_or(ProviderError::Protocol)?;
        for model in data {
            if !is_visible(model) {
                continue;
            }
            let model = parse_model(model)?;
            bytes = bytes
                .checked_add(model.id.len())
                .ok_or(ProviderError::ModelCatalogLimit)?;
            if bytes > MAX_CATALOG_BYTES {
                return Err(ProviderError::ModelCatalogLimit);
            }
            models.push(model);
        }
        let links = value.get("links");
        let next_link = match links {
            Some(Value::Object(links)) => match links.get("next") {
                Some(Value::Null) => None,
                Some(Value::String(link)) if !link.is_empty() => Some(link.as_str()),
                _ => return Err(ProviderError::Protocol),
            },
            None => None,
            _ => return Err(ProviderError::Protocol),
        };
        if let Some(link) = next_link {
            let url = next.join(link).map_err(|_| ProviderError::Protocol)?;
            if url.origin() != endpoint.origin()
                || url.path() != endpoint.path()
                || !url.username().is_empty()
                || url.password().is_some()
                || url.fragment().is_some()
            {
                return Err(ProviderError::Protocol);
            }
            next = url;
            expect_links = true;
            expect_cursor = false;
            continue;
        }
        match value.get("has_more") {
            Some(Value::Bool(true)) if !openrouter => {
                let cursor = value
                    .get("last_id")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                    .ok_or(ProviderError::Protocol)?;
                next = endpoint.clone();
                next.query_pairs_mut().append_pair("after", cursor);
                expect_cursor = true;
                expect_links = false;
                continue;
            }
            None | Some(Value::Bool(false)) => {}
            _ => return Err(ProviderError::Protocol),
        }
        let completeness = if openrouter || links.is_some() || value.get("has_more").is_some() {
            ModelListCompleteness::Complete
        } else {
            ModelListCompleteness::Incomplete
        };
        models.retain(|model| is_chat_model(&model.id));
        return Ok(ProviderModelList {
            models,
            completeness,
        });
    }
}
