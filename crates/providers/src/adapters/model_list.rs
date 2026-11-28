#[cfg(test)]
mod tests;

use std::collections::HashSet;

use reqwest::Client;
use serde_json::Value;
use tokio_util::sync::CancellationToken;
use url::Url;

use super::{Secret, shared};
use crate::{ModelListCompleteness, ProviderError, ProviderModelList};

const MAX_CATALOG_PAGES: usize = 10_000;
const MAX_CATALOG_BYTES: usize = 16 * 1024 * 1024;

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
    if openrouter {
        next.query_pairs_mut().append_pair("limit", "100");
    }
    let mut visited = HashSet::new();
    let mut models = Vec::new();
    let mut bytes = 0_usize;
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
        let mut request = client.get(next.clone());
        if let Some(secret) = secret {
            request = request.bearer_auth(secret.expose());
        }
        let response = shared::send_cancellable(request, cancellation).await?;
        let value = shared::response_json_bounded(
            shared::checked_response(response, cancellation).await?,
            cancellation,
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
            let id = model
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.trim().is_empty())
                .ok_or(ProviderError::Protocol)?;
            bytes = bytes
                .checked_add(id.len())
                .ok_or(ProviderError::ModelCatalogLimit)?;
            if bytes > MAX_CATALOG_BYTES {
                return Err(ProviderError::ModelCatalogLimit);
            }
            models.push(id.to_owned());
        }
        let links = value.get("links");
        let next_link = match links {
            Some(Value::Object(links)) => match links.get("next") {
                Some(Value::Null) => None,
                Some(Value::String(link)) if !link.is_empty() => Some(link.as_str()),
                _ => return Err(ProviderError::Protocol),
            },
            None if !openrouter => None,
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
        if openrouter {
            let total = value
                .get("total_count")
                .and_then(Value::as_u64)
                .ok_or(ProviderError::Protocol)?;
            if u64::try_from(models.len()).ok() != Some(total) {
                return Err(ProviderError::Protocol);
            }
        }
        let completeness = if openrouter || links.is_some() || value.get("has_more").is_some() {
            ModelListCompleteness::Complete
        } else {
            ModelListCompleteness::Incomplete
        };
        return Ok(ProviderModelList {
            model_ids: models,
            completeness,
        });
    }
}
