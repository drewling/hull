use super::route_config::read_route_config;
use super::{HostProviderConfigError, RouteId, read_routes, write_route_config_atomically};
use std::path::Path;

/// Finds or adds a route for `model` on `base_id`'s credentials. `effort`, when given, must match
/// exactly; otherwise any effort is reused and a new route copies the base route's effort.
pub(crate) fn ensure_catalog_route(
    data_dir: &Path,
    base_id: &RouteId,
    model: &str,
    effort: Option<&str>,
) -> Result<RouteId, HostProviderConfigError> {
    let path = super::host_provider_routes_path(data_dir);
    if std::fs::symlink_metadata(&path)
        .map_err(HostProviderConfigError::Read)?
        .file_type()
        .is_symlink()
    {
        return Err(HostProviderConfigError::Invalid);
    }
    let (file, original) = read_routes(&path)?.ok_or(HostProviderConfigError::Invalid)?;
    let base = file
        .routes
        .iter()
        .find(|route| route.id == base_id.as_str())
        .filter(|route| route.credential_route.is_none())
        .ok_or(HostProviderConfigError::Invalid)?;
    let oauth = match base.auth.unwrap_or(super::RouteAuth::ApiKey) {
        super::RouteAuth::OpenaiSiwc => Some(super::AuthProvider::OpenAi),
        super::RouteAuth::AnthropicSubscriptionOauth => Some(super::AuthProvider::Anthropic),
        super::RouteAuth::ApiKey => None,
    };
    if let Some(provider) = oauth
        && super::auth::route_credential_reference(data_dir, provider, &base.id)
            .map_err(HostProviderConfigError::AuthMetadata)?
            .is_none()
    {
        return Err(HostProviderConfigError::Invalid);
    }
    let effort_matches = |route: &hull_providers::RouteEntry| {
        effort.is_none_or(|effort| route.effort.as_deref() == Some(effort))
    };
    if base.model == model && effort_matches(base) {
        return Ok(base_id.clone());
    }
    if let Some(existing) = file.routes.iter().find(|route| {
        route.model == model
            && route.credential_route.as_deref() == Some(base_id.as_str())
            && effort_matches(route)
    }) {
        return Ok(RouteId::from(existing.id.as_str()));
    }
    let (id, bytes) = append_catalog_route(&original, base_id, model, effort)?;
    // Recheck before replacement, but an independent writer can still race the rename.
    // This is not a compare-and-swap; the user can retry after a detected change.
    if read_route_config(&path).map_err(HostProviderConfigError::Read)? != original {
        return Err(HostProviderConfigError::Invalid);
    }
    write_route_config_atomically(&path, &bytes).map_err(HostProviderConfigError::Read)?;
    Ok(id)
}

fn append_catalog_route(
    original: &[u8],
    base_id: &RouteId,
    model: &str,
    effort: Option<&str>,
) -> Result<(RouteId, Vec<u8>), HostProviderConfigError> {
    let mut document: serde_json::Value =
        serde_json::from_slice(original).map_err(HostProviderConfigError::InvalidJson)?;
    let routes = document
        .get_mut("routes")
        .and_then(serde_json::Value::as_array_mut)
        .ok_or(HostProviderConfigError::Invalid)?;
    let mut route = routes
        .iter()
        .find(|route| route.get("id").and_then(serde_json::Value::as_str) == Some(base_id.as_str()))
        .cloned()
        .ok_or(HostProviderConfigError::Invalid)?;
    let id = format!("catalog-{}", hull_core::CommandId::new());
    let fields = route
        .as_object_mut()
        .ok_or(HostProviderConfigError::Invalid)?;
    fields.insert("id".into(), id.clone().into());
    fields.insert("provider_id".into(), id.clone().into());
    fields.insert("model".into(), model.into());
    fields.insert("enabled".into(), true.into());
    fields.insert("credential_route".into(), base_id.as_str().into());
    if let Some(effort) = effort {
        fields.insert("effort".into(), effort.into());
    }
    routes.push(route);
    let bytes =
        serde_json::to_vec_pretty(&document).map_err(HostProviderConfigError::InvalidJson)?;
    let mut validated: hull_providers::RouteFile =
        serde_json::from_slice(&bytes).map_err(HostProviderConfigError::InvalidJson)?;
    validated
        .prepare()
        .map_err(|_| HostProviderConfigError::Invalid)?;
    Ok((RouteId::from(id.as_str()), bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_config::{host_provider_routes_path, load_host_provider_routes};

    #[test]
    fn catalog_model_alias_preserves_the_source_credential_identity() {
        let root = tempfile::tempdir().unwrap();
        let path = host_provider_routes_path(root.path());
        let models = hull_providers::models_for_provider("openai").collect::<Vec<_>>();
        let base = models.first().expect("default model").id;
        let candidate = models.get(1).expect("another model").id;
        let document = serde_json::json!({"default_route":"base","routes":[{"id":"base","provider_id":"provider","credential_ref":"synthetic-key-ref","provider":"openai","endpoint":"https://api.openai.com/v1","model":base}]});
        std::fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
        let alias_id =
            ensure_catalog_route(root.path(), &RouteId::from("base"), candidate, None).unwrap();
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let alias = saved["routes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|route| route["id"] == alias_id.as_str())
            .expect("new model alias is persisted");
        assert_eq!(alias["credential_ref"], "synthetic-key-ref");
        assert_eq!(alias["credential_route"], "base");

        let loaded = load_host_provider_routes(root.path()).unwrap();
        let loaded_alias = loaded
            .routes
            .iter()
            .find(|route| route.id == alias_id)
            .expect("model alias loads");
        assert_eq!(
            loaded_alias
                .credential
                .as_ref()
                .map(hull_providers::CredentialRef::as_str),
            Some("synthetic-key-ref")
        );
    }
}
