use std::collections::HashSet;

use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::{AnthropicAdapter, AnthropicCredentials, AuthError, OAUTH_BETA_HEADERS};
use crate::{
    FailureKind, ModelListCompleteness, ProviderError, ProviderModel, ProviderModelList, Route,
    adapters::Secret,
};
use url::Url;

pub(super) struct ModelListPage {
    pub(super) models: Vec<ProviderModel>,
    pub(super) next_cursor: Option<String>,
    pub(super) source_host: Option<String>,
    pub(super) http_status: Option<u16>,
}

pub(super) async fn list_models(
    adapter: &AnthropicAdapter,
    route: Route,
    cancellation: CancellationToken,
) -> Result<ProviderModelList, ProviderError> {
    if route.provider != adapter.provider_id
        || route.endpoint().trim_end_matches('/') != adapter.base_url
    {
        return Err(ProviderError::UnsupportedCapability);
    }
    if cancellation.is_cancelled() {
        return Err(ProviderError::Cancelled);
    }
    let credential_ref = route
        .credential
        .as_ref()
        .ok_or(ProviderError::Authentication)?;
    let (secret, oauth) = match adapter.credentials.clone() {
        AnthropicCredentials::ApiKey(source) => (
            source
                .resolve(credential_ref)
                .map_err(AuthError::into_provider_error)?,
            false,
        ),
        AnthropicCredentials::Subscription(sessions) => (
            sessions
                .valid_access_token(credential_ref)
                .await
                .map_err(|source| match source {
                    crate::adapters::OAuthError::Refused { status, code } => {
                        ProviderError::HttpResponse {
                            status,
                            message: code.map(str::to_owned),
                            source: Box::new(ProviderError::with_source(
                                FailureKind::Authentication,
                                ProviderError::Authentication,
                            )),
                        }
                    }
                    source if source.is_keychain_denied() => ProviderError::KeychainAccessDenied,
                    source => ProviderError::with_source(FailureKind::Authentication, source),
                })?,
            true,
        ),
    };
    let mut cursors = HashSet::new();
    let mut models = Vec::new();
    let mut after_id = None;
    let mut body_budget = super::super::model_list::MAX_CATALOG_BYTES;
    loop {
        if cancellation.is_cancelled() {
            return Err(ProviderError::Cancelled);
        }
        if cursors.len() >= super::super::model_list::MAX_CATALOG_PAGES {
            return Err(ProviderError::ModelCatalogLimit);
        }
        let page = request_models_page(
            adapter,
            &secret,
            oauth,
            (after_id.as_deref(), &mut body_budget),
            &cancellation,
        )
        .await?;
        models.extend(page.models);
        let Some(next_cursor) = page.next_cursor else {
            return Ok(ProviderModelList {
                models,
                completeness: ModelListCompleteness::Complete,
                source_host: page.source_host,
                http_status: page.http_status,
            });
        };
        if !cursors.insert(next_cursor.clone()) {
            return Err(ProviderError::Protocol);
        }
        after_id = Some(next_cursor);
    }
}

pub(super) async fn request_models_page(
    adapter: &AnthropicAdapter,
    secret: &Secret,
    oauth: bool,
    (after_id, body_budget): (Option<&str>, &mut usize),
    cancellation: &CancellationToken,
) -> Result<ModelListPage, ProviderError> {
    let client = adapter.client.clone()?;
    let mut url = Url::parse(&AnthropicAdapter::endpoint_url(
        &adapter.base_url,
        "models",
        oauth,
    ))
    .map_err(|_| ProviderError::Protocol)?;
    {
        let mut query = url.query_pairs_mut();
        query.append_pair("limit", "1000");
        if let Some(after_id) = after_id {
            query.append_pair("after_id", after_id);
        }
    }
    let mut request = client
        .get(url)
        .timeout(std::time::Duration::from_secs(15))
        .header("anthropic-version", "2023-06-01");
    request = if oauth {
        request
            .header("authorization", format!("Bearer {}", secret.expose()))
            .header("anthropic-beta", OAUTH_BETA_HEADERS)
    } else {
        request.header("x-api-key", secret.expose())
    };
    let response = super::super::shared::send_cancellable(request, cancellation).await?;
    let source_host = response.url().host_str().map(str::to_owned);
    let http_status = Some(response.status().as_u16());
    let value = super::super::shared::response_json_with_budget(
        super::super::shared::checked_response(response, cancellation, false).await?,
        cancellation,
        body_budget,
        || ProviderError::ModelCatalogLimit,
    )
    .await?;
    let page = value
        .get("data")
        .and_then(Value::as_array)
        .ok_or(ProviderError::Protocol)?;
    let models = page
        .iter()
        .map(|value| {
            let mut model = super::super::model_list::parse_model(value)?;
            if let Some(effort) = value
                .pointer("/capabilities/effort")
                .and_then(Value::as_object)
            {
                model.supported_efforts = effort
                    .iter()
                    .filter(|(_, capability)| {
                        capability.get("supported").and_then(Value::as_bool) == Some(true)
                    })
                    .map(|(level, _)| level.clone())
                    .collect();
            }
            Ok(model)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let has_more = value
        .get("has_more")
        .and_then(Value::as_bool)
        .ok_or(ProviderError::Protocol)?;
    let next_cursor = if has_more {
        if page.is_empty() {
            return Err(ProviderError::Protocol);
        }
        Some(
            value
                .get("last_id")
                .and_then(Value::as_str)
                .filter(|id| super::super::model_list::safe_cursor(id, Some(secret)))
                .filter(|id| {
                    page.last()
                        .and_then(|model| model.get("id"))
                        .and_then(Value::as_str)
                        == Some(*id)
                })
                .ok_or(ProviderError::Protocol)?
                .to_owned(),
        )
    } else {
        None
    };
    Ok(ModelListPage {
        models,
        next_cursor,
        source_host,
        http_status,
    })
}
