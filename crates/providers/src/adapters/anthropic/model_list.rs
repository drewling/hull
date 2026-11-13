use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::{AnthropicAdapter, AnthropicCredentials, AuthError, OAUTH_BETA_HEADERS};
use crate::{FailureKind, ProviderError, Route};

pub(super) async fn list_models(
    adapter: &AnthropicAdapter,
    route: Route,
    cancellation: CancellationToken,
) -> Result<Vec<String>, ProviderError> {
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
                .map_err(|source| {
                    if source.is_keychain_denied() {
                        ProviderError::KeychainAccessDenied
                    } else {
                        ProviderError::with_source(FailureKind::Authentication, source)
                    }
                })?,
            true,
        ),
    };
    let client = adapter.client.clone()?;
    let url = AnthropicAdapter::endpoint_url(&adapter.base_url, "models?limit=1000", oauth);
    let mut request = client.get(url).header("anthropic-version", "2023-06-01");
    request = if oauth {
        request
            .header("authorization", format!("Bearer {}", secret.expose()))
            .header("anthropic-beta", OAUTH_BETA_HEADERS)
    } else {
        request.header("x-api-key", secret.expose())
    };
    let response = super::super::shared::send_cancellable(request, &cancellation).await?;
    let value = super::super::shared::response_json_bounded(
        super::super::shared::checked_response(response, &cancellation).await?,
        &cancellation,
    )
    .await?;
    let models = value
        .get("data")
        .and_then(Value::as_array)
        .ok_or(ProviderError::Protocol)?;
    Ok(models
        .iter()
        .filter_map(|model| model.get("id").and_then(Value::as_str).map(str::to_owned))
        .collect())
}
