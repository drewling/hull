use crate::{Runtime, RuntimeError};
use hull_core::ProjectId;
use std::{collections::BTreeMap, sync::Mutex};

// Keychain replaces the entire item. Serialize edits and deletion across windows.
static EDIT: Mutex<()> = Mutex::new(());

fn service(project: ProjectId) -> String {
    format!("hull.project-environment.{project}")
}

fn legacy_service(project: ProjectId) -> String {
    format!("hull.project-secret.{project}.exa")
}

pub(crate) fn load(project: ProjectId) -> Result<BTreeMap<String, String>, RuntimeError> {
    let Some((_, bytes)) = hull_keychain::read_credentials(&service(project))
        .map_err(|_| RuntimeError::ProjectSecretsUnavailable)?
    else {
        return Ok(BTreeMap::new());
    };
    let entries: BTreeMap<String, String> =
        serde_json::from_slice(&bytes).map_err(|_| RuntimeError::ProjectSecretsUnavailable)?;
    for (name, value) in &entries {
        Runtime::validate_project_secret(name, value)?;
    }
    Ok(entries)
}

impl Runtime {
    pub(crate) async fn delete_project_data(&self, project: ProjectId) -> Result<(), RuntimeError> {
        let runtime = self.clone();
        crate::store_workers::call(&self.inner.store_workers, self.inner.store.clone(), move |store| {
            let _guard = EDIT.lock().map_err(|_| RuntimeError::ProjectSecretsUnavailable)?;
            let mut removed = Vec::new();
            let result = (|| {
                for name in [service(project), legacy_service(project)] {
                    if let Some(saved) = hull_keychain::read_credentials(&name)
                        .map_err(|_| RuntimeError::ProjectSecretsUnavailable)? {
                        hull_keychain::delete_credentials(&name)
                            .map_err(|_| RuntimeError::ProjectSecretsUnavailable)?;
                        removed.push((name, saved));
                    }
                }
                store.delete_project(project).map_err(RuntimeError::from_store)
            })();
            if let Err(error) = result {
                let mut restored = true;
                for (name, (account, value)) in removed {
                    if hull_keychain::write_credentials(&name, &account, &value).is_err() {
                        tracing::error!(%project, "could not restore project credentials after failed deletion");
                        restored = false;
                    }
                }
                return Err(if restored {
                    error
                } else {
                    RuntimeError::ProjectSecretRestoreFailed
                });
            }
            runtime.notify_project_team_definition_change(None);
            Ok(())
        }).await
    }

    /// Checks a portable environment name and a value that can be passed to a process.
    pub fn validate_project_secret(name: &str, value: &str) -> Result<(), RuntimeError> {
        if name.is_empty()
            || name.as_bytes()[0].is_ascii_digit()
            || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            || value.is_empty()
            || value.contains('\0')
        {
            return Err(RuntimeError::InvalidProjectSecret);
        }
        Ok(())
    }

    /// Returns only the variable names and whether a beta.8 search credential remains.
    pub async fn project_secret_names(
        &self,
        project: ProjectId,
    ) -> Result<(Vec<String>, bool), RuntimeError> {
        self.blocking_call(move || {
            let legacy = hull_keychain::read_credentials(&legacy_service(project))
                .map_err(|_| RuntimeError::ProjectSecretsUnavailable)?
                .is_some();
            Ok((load(project)?.into_keys().collect(), legacy))
        })
        .await
    }

    /// Set one variable for future project commands, or remove it with None.
    pub async fn set_project_secret(
        &self,
        project: ProjectId,
        name: String,
        value: Option<String>,
    ) -> Result<(), RuntimeError> {
        crate::store_workers::call(
            &self.inner.store_workers,
            self.inner.store.clone(),
            move |store| {
                let _guard = EDIT
                    .lock()
                    .map_err(|_| RuntimeError::ProjectSecretsUnavailable)?;
                store
                    .project_root(project)
                    .map_err(RuntimeError::from_store)?;
                let mut entries = load(project)?;
                if let Some(value) = value {
                    Self::validate_project_secret(&name, &value)?;
                    entries.insert(name, value);
                } else {
                    entries.remove(&name);
                }
                if entries.is_empty() {
                    hull_keychain::delete_credentials(&service(project))
                } else {
                    let bytes = serde_json::to_vec(&entries)
                        .map_err(|_| RuntimeError::ProjectSecretsUnavailable)?;
                    hull_keychain::write_credentials(&service(project), "environment", &bytes)
                }
                .map_err(|_| RuntimeError::ProjectSecretsUnavailable)
            },
        )
        .await
    }

    /// Never grant shell access to a key previously restricted to web search.
    pub async fn remove_legacy_project_search_key(
        &self,
        project: ProjectId,
    ) -> Result<(), RuntimeError> {
        self.blocking_call(move || {
            hull_keychain::delete_credentials(&legacy_service(project))
                .map_err(|_| RuntimeError::ProjectSecretsUnavailable)
        })
        .await
    }
}
