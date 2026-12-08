use super::{HostProviderConfigError, RouteEditor, RouteId};
use std::path::Path;

/// Finds or adds a route for `model` on `base_id`'s credentials. `effort`, when given, must match
/// exactly; otherwise any effort is reused and a new route copies the base route's effort only
/// when `supported_efforts` lists it, so a model never starts on a level it does not offer.
pub(crate) fn ensure_catalog_route(
    data_dir: &Path,
    base_id: &RouteId,
    model: &str,
    effort: Option<&str>,
    supported_efforts: &[String],
) -> Result<RouteId, HostProviderConfigError> {
    let mut editor = RouteEditor::open(data_dir)?;
    let file = &editor.file;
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
    let base_model = base.model.clone();
    let effort_matches = |route: &hull_providers::RouteEntry| {
        effort.is_none_or(|effort| route.effort.as_deref() == Some(effort))
    };
    let base_effort_is_supported = base
        .effort
        .as_deref()
        .is_none_or(|inherited| supported_efforts.iter().any(|level| level == inherited));
    let base_matches = base_model == model && effort_matches(base);
    if base_matches && (effort.is_some() || base_effort_is_supported) {
        return Ok(base_id.clone());
    }
    let existing = file.routes.iter().find(|route| {
        route.model == model
            && route.credential_route.as_deref() == Some(base_id.as_str())
            && effort_matches(route)
    });
    if let Some(existing) = existing {
        let existing_id = RouteId::from(existing.id.as_str());
        let existing_effort_is_supported = existing
            .effort
            .as_deref()
            .is_none_or(|level| supported_efforts.iter().any(|supported| supported == level));
        if effort.is_some() || existing_effort_is_supported {
            return Ok(existing_id);
        }
        let fields = editor
            .routes_mut()?
            .iter_mut()
            .find(|route| {
                route.get("id").and_then(serde_json::Value::as_str) == Some(existing_id.as_str())
            })
            .and_then(serde_json::Value::as_object_mut)
            .ok_or(HostProviderConfigError::Invalid)?;
        fields.remove("effort");
        editor.save()?;
        return Ok(existing_id);
    }
    let routes = editor.routes_mut()?;
    if base_matches && effort.is_none() {
        let fields = routes
            .iter_mut()
            .find(|route| {
                route.get("id").and_then(serde_json::Value::as_str) == Some(base_id.as_str())
            })
            .and_then(serde_json::Value::as_object_mut)
            .ok_or(HostProviderConfigError::Invalid)?;
        fields.remove("effort");
        editor.save()?;
        return Ok(base_id.clone());
    }
    let id = format!("catalog-{}", hull_core::CommandId::new());
    let mut route = routes
        .iter()
        .find(|route| route.get("id").and_then(serde_json::Value::as_str) == Some(base_id.as_str()))
        .cloned()
        .ok_or(HostProviderConfigError::Invalid)?;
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
    } else if !fields
        .get("effort")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|inherited| supported_efforts.iter().any(|level| level == inherited))
    {
        fields.remove("effort");
    }
    routes.push(route);
    editor.save()?;
    Ok(RouteId::from(id.as_str()))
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
            ensure_catalog_route(root.path(), &RouteId::from("base"), candidate, None, &[])
                .unwrap();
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

    #[test]
    fn a_new_model_route_keeps_the_base_effort_only_when_the_model_lists_it() {
        let root = tempfile::tempdir().unwrap();
        let path = host_provider_routes_path(root.path());
        let document = serde_json::json!({"default_route":"base","routes":[{"id":"base","provider_id":"provider","credential_ref":"synthetic-key-ref","provider":"openai","endpoint":"https://api.openai.com/v1","model":"first","effort":"xhigh"}]});
        std::fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
        let base = RouteId::from("base");
        let effort_of = |id: &RouteId| {
            let saved: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            saved["routes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|route| route["id"] == id.as_str())
                .unwrap()["effort"]
                .clone()
        };
        let kept =
            ensure_catalog_route(root.path(), &base, "second", None, &["xhigh".into()]).unwrap();
        assert_eq!(effort_of(&kept), "xhigh");
        let dropped =
            ensure_catalog_route(root.path(), &base, "third", None, &["low".into()]).unwrap();
        assert!(effort_of(&dropped).is_null());
    }

    #[test]
    fn selecting_a_model_again_clears_its_unsupported_base_effort() {
        let root = tempfile::tempdir().unwrap();
        let path = host_provider_routes_path(root.path());
        let document = serde_json::json!({"default_route":"base","routes":[{"id":"base","provider_id":"provider","credential_ref":"synthetic-key-ref","provider":"openai","endpoint":"https://api.openai.com/v1","model":"first","effort":"xhigh"}]});
        std::fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();

        let route =
            ensure_catalog_route(root.path(), &RouteId::from("base"), "first", None, &[]).unwrap();
        assert_eq!(route, RouteId::from("base"));
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(saved["routes"][0]["effort"].is_null());
    }

    #[test]
    fn selecting_a_reused_alias_clears_its_unsupported_effort() {
        let root = tempfile::tempdir().unwrap();
        let path = host_provider_routes_path(root.path());
        let document = serde_json::json!({"default_route":"base","routes":[
            {"id":"base","provider_id":"provider","credential_ref":"synthetic-key-ref","provider":"openai","endpoint":"https://api.openai.com/v1","model":"first"},
            {"id":"alias","provider_id":"alias","credential_route":"base","credential_ref":"synthetic-key-ref","provider":"openai","endpoint":"https://api.openai.com/v1","model":"second","effort":"xhigh"}
        ]});
        std::fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();

        let route =
            ensure_catalog_route(root.path(), &RouteId::from("base"), "second", None, &[]).unwrap();
        assert_eq!(route, RouteId::from("alias"));
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(saved["routes"][1]["effort"].is_null());
    }
}
