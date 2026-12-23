#[cfg(test)]
mod tests;

use std::collections::HashSet;

use base64::Engine as _;
use reqwest::Client;
use serde_json::Value;
use tokio_util::sync::CancellationToken;
use url::Url;

use super::{Secret, shared};
use crate::{
    ModelListCompleteness, ProviderError, ProviderModel, ProviderModelList, ProviderModelPricing,
};

pub(super) const MAX_CATALOG_PAGES: usize = 10_000;
pub(super) const MAX_CATALOG_BYTES: usize = 16 * 1024 * 1024;

pub(super) fn safe_cursor(value: &str, secret: Option<&Secret>) -> bool {
    if value.is_empty()
        || value.len() > 128
        || !value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':' | b'/')
        })
    {
        return false;
    }
    let Some(secret) = secret
        .map(Secret::expose)
        .filter(|secret| !secret.is_empty())
    else {
        return true;
    };
    let hex: String = secret
        .as_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let encoded = [
        base64::engine::general_purpose::STANDARD.encode(secret),
        base64::engine::general_purpose::STANDARD_NO_PAD.encode(secret),
        base64::engine::general_purpose::URL_SAFE.encode(secret),
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(secret),
    ];
    !value.contains(secret)
        && !value.to_ascii_lowercase().contains(&hex)
        && !encoded.iter().any(|encoded| value.contains(encoded))
}

pub(super) fn codex_account_id(token: &str) -> Option<String> {
    let payload = token.split('.').nth(1)?;
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    let claims: Value = serde_json::from_slice(&decoded).ok()?;
    claims
        .pointer("/https:~1~1api.openai.com~1auth/chatgpt_account_id")
        .and_then(Value::as_str)
        .filter(|account| !account.is_empty())
        .map(str::to_owned)
}

pub(super) async fn list_codex_models(
    client: &Client,
    url: &str,
    secret: &Secret,
    account: Option<&str>,
    cancellation: &CancellationToken,
) -> Result<ProviderModelList, ProviderError> {
    let account = account.ok_or(ProviderError::CodexAccountUnavailable)?;
    let response = shared::send_cancellable(
        client
            .get(url)
            .timeout(std::time::Duration::from_secs(15))
            .bearer_auth(secret.expose())
            .header("chatgpt-account-id", account)
            .header("originator", "hull"),
        cancellation,
    )
    .await?;
    let source_host = response.url().host_str().map(str::to_owned);
    let http_status = Some(response.status().as_u16());
    let mut budget = MAX_CATALOG_BYTES;
    let value = shared::response_json_with_budget(
        shared::checked_response(response, cancellation, Some(secret.expose())).await?,
        cancellation,
        &mut budget,
        || ProviderError::ModelCatalogLimit,
    )
    .await?;
    let entries = value
        .get("models")
        .and_then(Value::as_array)
        .ok_or(ProviderError::Protocol)?;
    let models = entries
        .iter()
        .filter_map(|model| {
            if matches!(
                model.get("visibility").and_then(Value::as_str),
                Some("hide" | "hidden")
            ) {
                return None;
            }
            let mut model = model.clone();
            let id = model
                .get("slug")
                .and_then(Value::as_str)
                .or_else(|| model.get("id").and_then(Value::as_str))?
                .to_owned();
            model
                .as_object_mut()?
                .insert("id".into(), Value::String(id));
            let mut parsed = parse_model(&model).ok()?;
            // Signed-in accounts distinguish the default window from the available maximum.
            if let Some(maximum) = positive_limit(&model, "/max_context_window") {
                parsed.context_window_tokens = Some(maximum);
            }
            Some(parsed)
        })
        .collect();
    Ok(ProviderModelList {
        models,
        completeness: ModelListCompleteness::Complete,
        source_host,
        http_status,
    })
}

fn positive_limit(value: &Value, pointer: &str) -> Option<u32> {
    value
        .pointer(pointer)?
        .as_u64()
        .and_then(|number| u32::try_from(number).ok())
        .filter(|number| *number > 0)
}

pub(super) fn parse_model(value: &Value) -> Result<ProviderModel, ProviderError> {
    let id = value
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| {
            !id.trim().is_empty() && id.len() <= 512 && !id.chars().any(shared::unsafe_character)
        })
        .ok_or(ProviderError::Protocol)?;
    let display_name = value
        .get("display_name")
        .and_then(Value::as_str)
        .or_else(|| value.get("name").and_then(Value::as_str))
        .map(|name| {
            name.chars()
                .filter(|c| !shared::unsafe_character(*c))
                .take(200)
                .collect::<String>()
        })
        .filter(|name| !name.trim().is_empty());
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
        context_window_tokens: positive_limit(value, "/max_input_tokens")
            .or_else(|| positive_limit(value, "/top_provider/context_length"))
            .or_else(|| positive_limit(value, "/context_length"))
            .or_else(|| positive_limit(value, "/context_window")),
        max_output_tokens: positive_limit(value, "/max_tokens")
            .or_else(|| positive_limit(value, "/top_provider/max_completion_tokens")),
        pricing,
        accepts_images: ["/architecture/input_modalities", "/input_modalities"]
            .iter()
            .find_map(|pointer| value.pointer(pointer)?.as_array())
            .map(|types| types.iter().any(|kind| kind == "image")),
        supported_efforts: ordered_efforts(
            value
                .get("supported_reasoning_levels")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|level| level.get("effort").and_then(Value::as_str))
                .map(str::to_owned)
                .collect(),
        ),
        speeds: value
            .get("service_tiers")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|tier| {
                // The same wire rules as an effort: short, printable and safe to show.
                let id = tier.get("id")?.as_str().filter(|id| valid_effort(id))?;
                let name = tier
                    .get("name")?
                    .as_str()
                    .filter(|name| valid_effort(name))?;
                Some(crate::ProviderSpeed {
                    id: id.to_owned(),
                    name: name.to_owned(),
                })
            })
            .collect(),
    })
}

/// Whether a provider effort wire value is safe to display and send.
pub fn valid_effort(level: &str) -> bool {
    !level.trim().is_empty() && level.len() <= 512 && !level.chars().any(shared::unsafe_character)
}

/// Orders effort levels from least to most, with unknown levels last in the provider's order.
pub fn ordered_efforts(mut levels: Vec<String>) -> Vec<String> {
    use std::collections::HashSet;
    const ORDER: [&str; 7] = ["none", "minimal", "low", "medium", "high", "xhigh", "max"];
    levels.retain(|level| valid_effort(level));
    levels.sort_by_key(|level| {
        ORDER
            .iter()
            .position(|known| known == level)
            .unwrap_or(ORDER.len())
    });
    let mut seen = HashSet::new();
    levels.retain(|level| seen.insert(level.clone()));
    levels
}

pub(super) async fn list_compatible_models(
    client: &Client,
    base_url: &str,
    secret: Option<&Secret>,
    openrouter: bool,
    cancellation: &CancellationToken,
) -> Result<ProviderModelList, ProviderError> {
    let endpoint = Url::parse(&format!("{}/models", base_url.trim_end_matches('/')))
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
        let source_host = response.url().host_str().map(str::to_owned);
        let http_status = Some(response.status().as_u16());
        let value = shared::response_json_with_budget(
            shared::checked_response(response, cancellation, secret.map(|secret| secret.expose()))
                .await?,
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
        for value in data {
            let model = parse_model(value)?;
            bytes = bytes
                .checked_add(model.id.len())
                .ok_or(ProviderError::ModelCatalogLimit)?;
            if bytes > MAX_CATALOG_BYTES {
                return Err(ProviderError::ModelCatalogLimit);
            }
            models.push((value.get("created").and_then(Value::as_u64), model));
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
            let mut keys = HashSet::new();
            for (key, value) in url.query_pairs() {
                if !keys.insert(key.clone())
                    || !safe_cursor(&key, secret)
                    || !safe_cursor(&value, secret)
                    || match key.as_ref() {
                        "offset" | "limit" => {
                            value.len() > 10 || !value.bytes().all(|byte| byte.is_ascii_digit())
                        }
                        "after" => {
                            data.last()
                                .and_then(|model| model.get("id"))
                                .and_then(Value::as_str)
                                != Some(value.as_ref())
                        }
                        _ => true,
                    }
                {
                    return Err(ProviderError::Protocol);
                }
            }
            if keys.is_empty() {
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
                    .filter(|id| safe_cursor(id, secret))
                    .filter(|id| {
                        data.last()
                            .and_then(|model| model.get("id"))
                            .and_then(Value::as_str)
                            == Some(*id)
                    })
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
        let completeness = if openrouter
            || base_url.trim_end_matches('/') == "https://api.openai.com/v1"
            || links.is_some()
            || value.get("has_more").is_some()
        {
            ModelListCompleteness::Complete
        } else {
            ModelListCompleteness::Incomplete
        };
        if models.iter().all(|(created, _)| created.is_some()) {
            models.sort_by_key(|(created, _)| std::cmp::Reverse(*created));
        }
        return Ok(ProviderModelList {
            models: models.into_iter().map(|(_, model)| model).collect(),
            completeness,
            source_host,
            http_status,
        });
    }
}
