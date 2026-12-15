use crate::{Runtime, RuntimeError};
use hull_core::ProjectId;
use hull_providers::adapters::Secret;

use crate::web_search::WebSearchProvider;

fn service(project: ProjectId, provider: WebSearchProvider) -> String {
    format!("hull.project-secret.{project}.{}", provider.label())
}

fn checked_name(name: &str) -> Result<&str, RuntimeError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(RuntimeError::InvalidProjectWebSearchKey);
    }
    Ok(name)
}

fn replace_web_search_secret(
    project: ProjectId,
    provider: WebSearchProvider,
    name: &str,
    value: &Secret,
) -> Result<(), RuntimeError> {
    let name = checked_name(name)?;
    if value.expose().trim().is_empty() {
        return Err(RuntimeError::InvalidProjectWebSearchKey);
    }
    gpui_platform_apple::keychain::write_credentials(
        &service(project, provider),
        name,
        value.expose().as_bytes(),
    )
    .map_err(|_| RuntimeError::ProjectWebSearchKeyUnavailable)
}

fn remove_web_search_secret(
    project: ProjectId,
    provider: WebSearchProvider,
) -> Result<(), RuntimeError> {
    gpui_platform_apple::keychain::delete_credentials(&service(project, provider))
        .map_err(|_| RuntimeError::ProjectWebSearchKeyUnavailable)
}

fn web_search_secret_name(
    project: ProjectId,
    provider: WebSearchProvider,
) -> Result<Option<String>, RuntimeError> {
    gpui_platform_apple::keychain::read_credentials(&service(project, provider))
        .map(|secret| secret.map(|(name, _)| name))
        .map_err(|_| RuntimeError::ProjectWebSearchKeyUnavailable)
}

pub(crate) fn web_search_secret(
    project: ProjectId,
    provider: WebSearchProvider,
) -> Result<Option<Secret>, RuntimeError> {
    let secret = gpui_platform_apple::keychain::read_credentials(&service(project, provider))
        .map_err(|_| RuntimeError::ProjectWebSearchKeyUnavailable)?;
    secret
        .map(|(_, value)| {
            String::from_utf8(value)
                .map(Secret::new)
                .map_err(|_| RuntimeError::ProjectWebSearchKeyUnavailable)
        })
        .transpose()
}

impl Runtime {
    /// Stores the only active `provider` key for `project` in the local login Keychain.
    ///
    /// The value is consumed for this call and is never written to the project, its transcript,
    /// or Runtime diagnostics. Replacing a key updates its user-visible `name` atomically.
    pub async fn replace_project_web_search_key(
        &self,
        project: ProjectId,
        provider: WebSearchProvider,
        name: String,
        value: String,
    ) -> Result<(), RuntimeError> {
        self.blocking_call(move || {
            replace_web_search_secret(project, provider, &name, &Secret::new(value))
        })
        .await
    }

    /// Returns the name of the active `provider` key for `project`, never its value.
    pub async fn project_web_search_key_name(
        &self,
        project: ProjectId,
        provider: WebSearchProvider,
    ) -> Result<Option<String>, RuntimeError> {
        self.blocking_call(move || web_search_secret_name(project, provider))
            .await
    }

    /// Removes the active `provider` key for `project` from the local login Keychain.
    pub async fn remove_project_web_search_key(
        &self,
        project: ProjectId,
        provider: WebSearchProvider,
    ) -> Result<(), RuntimeError> {
        self.blocking_call(move || remove_web_search_secret(project, provider))
            .await
    }
}
