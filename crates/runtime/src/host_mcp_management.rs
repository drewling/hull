use std::{collections::BTreeMap, path::PathBuf};

use hull_core::ContentHash;
use serde::Serialize;
use serde_json::{Map, Value};

use crate::{
    HostMcpEdit, HostMcpFieldPresence, HostMcpRecordedStatus, HostMcpSummary, HostMcpTestFailure,
    HostMcpTestResult, HostMcpTransport, McpFieldChange, Runtime, RuntimeError,
    host_mcp_registry::HostMcpChanges, project_mcp_config::validate_host_mcp_import,
};

#[cfg(not(windows))]
use crate::host_mcp_registry::{apply_host_mcp_changes, read_host_mcp_registry};

type Registry = BTreeMap<String, Value>;

#[cfg(all(test, windows))]
mod windows_tests;

impl Runtime {
    /// Reads host server metadata without exposing configuration values.
    ///
    /// # Errors
    /// Returns a redacted error when the registry or recorded status is unavailable.
    pub async fn host_mcp_servers(&self) -> Result<Vec<HostMcpSummary>, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let _permit = self
            .inner
            .host_mcp_mutation_gate
            .acquire()
            .await
            .map_err(|_| RuntimeError::ShuttingDown)?;
        let directory = self.host_mcp_directory()?;
        let saved_registry = self.read_mcp_registry(directory.clone()).await?;
        let registry =
            crate::project_mcp_config::with_builtin_mcp_servers(saved_registry.clone(), &directory);
        let host = self
            .inner
            .host_mcp
            .read()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        let failures = self
            .inner
            .mcp_failures
            .read()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        registry
            .into_iter()
            .map(|(name, server)| {
                let status = if server_enabled(&server)
                    && host
                        .sessions
                        .iter()
                        .any(|session| session.key().server() == name)
                {
                    HostMcpRecordedStatus::ToolsListed
                } else if let Some(failure) = failures
                    .get(&None)
                    .and_then(|entries| entries.iter().find(|entry| entry.server == name))
                    .filter(|_| server_enabled(&server))
                {
                    if failure.reason == crate::tools::SIGN_IN_NEEDED {
                        HostMcpRecordedStatus::NeedsSignIn
                    } else {
                        HostMcpRecordedStatus::Skipped
                    }
                } else {
                    HostMcpRecordedStatus::NotObserved
                };
                summarize(
                    name.clone(),
                    &server,
                    status,
                    is_builtin(&name, &saved_registry),
                )
            })
            .collect()
    }

    /// Connects to a saved or built-in host server once, even if disabled, and lists the tools
    /// seats would get. The test session is closed. An enabled server that was not live is then connected, so the
    /// recorded status matches.
    ///
    /// # Errors
    /// Returns an error when the registry is unavailable or has no such server; a server that
    /// cannot connect is a successful [`HostMcpTestResult::Failed`].
    pub async fn test_host_mcp_server(
        &self,
        name: String,
    ) -> Result<HostMcpTestResult, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let directory = self.host_mcp_directory()?;
        let mut server = self
            .read_mcp_registry(directory.clone())
            .await
            .map(|registry| {
                crate::project_mcp_config::with_builtin_mcp_servers(registry, &directory)
            })?
            .remove(&name)
            .ok_or(RuntimeError::McpRegistryChanged)?;
        let saved_enabled = server_enabled(&server);
        let key = name.clone();
        if let Some(fields) = server.as_object_mut() {
            fields.insert("enabled".into(), Value::Bool(true));
        }
        let (mut registrations, failures) =
            crate::project_mcp_config::load_host_mcp_servers(BTreeMap::from([(name, server)]));
        let (Some(registration), true) = (registrations.pop(), failures.is_empty()) else {
            return Ok(HostMcpTestResult::Failed(HostMcpTestFailure::InvalidConfig));
        };
        let connected = crate::tools::connect_with_timeout(
            registration,
            self.inner.shell_environment.as_ref(),
            Some(&crate::host_mcp_lifecycle::auth_directory(&directory)),
            tokio_util::sync::CancellationToken::new(),
        )
        .await;
        Ok(match connected {
            Ok(entry) => {
                crate::tools::close_logged(std::slice::from_ref(&entry.session)).await;
                let mut tools: Vec<_> = entry
                    .catalog
                    .tools
                    .into_iter()
                    .map(|tool| tool.name)
                    .collect();
                tools.sort();
                // An enabled server that now answers but was not live, such as one that failed
                // at startup, is connected through the same path a save uses.
                self.connect_if_not_live(&key, saved_enabled).await?;
                HostMcpTestResult::Connected(tools)
            }
            Err(failure) => HostMcpTestResult::Failed(failure),
        })
    }

    async fn connect_if_not_live(&self, name: &str, enabled: bool) -> Result<(), RuntimeError> {
        let live = || -> Result<bool, RuntimeError> {
            Ok(self
                .inner
                .host_mcp
                .read()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?
                .sessions
                .iter()
                .any(|session| session.key().server() == name))
        };
        if !enabled || live()? {
            return Ok(());
        }
        let _permit = self
            .inner
            .host_mcp_mutation_gate
            .acquire()
            .await
            .map_err(|_| RuntimeError::ShuttingDown)?;
        self.ensure_host_mcp_refresh_available()?;
        // Another change may have connected it while this waited for the gate.
        if live()? {
            return Ok(());
        }
        self.refresh_host_mcp()
            .await
            .map_err(|_| RuntimeError::McpSavedRefreshFailed)
    }

    /// Adds, edits or renames a host server using the displayed revision for an edit.
    ///
    /// # Errors
    /// Rejects invalid settings, stale revisions, duplicate names and persistence failures.
    pub async fn save_host_mcp_server(
        &self,
        original_name: Option<String>,
        name: String,
        edit: HostMcpEdit,
        expected_revision: Option<String>,
    ) -> Result<(), RuntimeError> {
        self.update_host_mcp(move |registry| {
            if name.trim() != name || !crate::project_mcp_config::valid_server_name(&name) {
                return Err(RuntimeError::InvalidToolRegistration);
            }
            let mut changes = HostMcpChanges::new();
            let (previous, target_expected) = match (original_name, expected_revision) {
                (Some(original), Some(expected)) => {
                    let previous = matching_server(registry, &original, &expected)?.clone();
                    if original == name {
                        (Some(previous.clone()), Some(previous))
                    } else {
                        changes.insert(original, (Some(previous.clone()), None));
                        (Some(previous), None)
                    }
                }
                (None, None) => (None, None),
                _ => return Err(RuntimeError::InvalidToolRegistration),
            };
            let replacement = edited_server(&name, previous.as_ref(), edit)?;
            changes.insert(name, (target_expected, Some(replacement)));
            Ok(changes)
        })
        .await
    }

    /// Signs in to a host HTTP server in the browser, then reconnects it. The wait for the
    /// browser does not hold the MCP mutation gate.
    ///
    /// # Errors
    /// Returns [`RuntimeError::McpSignInFailed`] when sign-in does not complete and
    /// [`RuntimeError::McpSavedRefreshFailed`] when the reconnect fails.
    pub async fn sign_in_host_mcp(&self, name: String) -> Result<(), RuntimeError> {
        let operation = self.begin_public_operation()?;
        let directory = self.host_mcp_directory()?;
        let runtime = self.clone();
        tokio::spawn(async move {
            let _operation = operation;
            let registry = runtime.read_mcp_registry(directory.clone()).await?;
            let endpoint = registry
                .get(&name)
                .and_then(|server| server.get("url")?.as_str().map(str::to_owned))
                .ok_or(RuntimeError::McpRegistryChanged)?;
            hull_mcp::sign_in(
                &endpoint,
                &crate::host_mcp_lifecycle::auth_directory(&directory),
                crate::auth::launch_browser,
            )
            .await
            .map_err(|_| RuntimeError::McpSignInFailed)?;
            let _permit = runtime
                .inner
                .host_mcp_mutation_gate
                .acquire()
                .await
                .map_err(|_| RuntimeError::ShuttingDown)?;
            runtime.ensure_host_mcp_refresh_available()?;
            runtime
                .refresh_host_mcp()
                .await
                .map_err(|_| RuntimeError::McpSavedRefreshFailed)
        })
        .await
        .map_err(|_| RuntimeError::StoreWorkerFailed)?
    }

    /// Sets the enabled flag only if the displayed entry still matches.
    ///
    /// # Errors
    /// Rejects stale or invalid entries and returns redacted persistence errors.
    pub async fn set_host_mcp_enabled(
        &self,
        name: String,
        enabled: bool,
        expected_revision: String,
    ) -> Result<(), RuntimeError> {
        let directory = self.host_mcp_directory()?;
        self.update_host_mcp(move |registry| {
            // A built-in server has no `mcp.json` entry until its switch writes one.
            let listed =
                crate::project_mcp_config::with_builtin_mcp_servers(registry.clone(), &directory);
            let original = matching_server(&listed, &name, &expected_revision)?.clone();
            let mut replacement = original.clone();
            replacement
                .as_object_mut()
                .ok_or(RuntimeError::InvalidToolRegistration)?
                .insert("enabled".into(), Value::Bool(enabled));
            if enabled && !validate_host_mcp_import(&name, &replacement) {
                return Err(RuntimeError::InvalidToolRegistration);
            }
            let saved = registry.get(&name).cloned();
            // A built-in keeps only its switch, so its bundled driver path never goes stale.
            if listed.get(&name) != saved.as_ref()
                && saved
                    .as_ref()
                    .is_none_or(|server| server.get("command").is_none())
            {
                replacement = serde_json::json!({ "enabled": enabled });
            }
            Ok(HostMcpChanges::from([(name, (saved, Some(replacement)))]))
        })
        .await
    }

    /// Removes only the displayed revision of a host server.
    ///
    /// # Errors
    /// Rejects missing or stale entries and returns redacted persistence errors.
    pub async fn remove_host_mcp_server(
        &self,
        name: String,
        expected_revision: String,
    ) -> Result<(), RuntimeError> {
        self.update_host_mcp(move |registry| {
            let original = matching_server(registry, &name, &expected_revision)?.clone();
            Ok(HostMcpChanges::from([(name, (Some(original), None))]))
        })
        .await
    }

    pub(super) fn host_mcp_directory(&self) -> Result<PathBuf, RuntimeError> {
        self.inner
            .hook_config_paths
            .as_ref()
            .map(|paths| paths.user_data_dir.clone())
            .ok_or(RuntimeError::InvalidToolRegistration)
    }

    async fn read_mcp_registry(&self, directory: PathBuf) -> Result<Registry, RuntimeError> {
        #[cfg(windows)]
        let root = super::host_mcp_registry::clone_pinned_data_root(self)
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        #[cfg(windows)]
        let _ = directory;
        self.blocking_call(move || {
            #[cfg(windows)]
            let result = super::host_mcp_registry::read_host_mcp_registry_pinned(&root)
                .map_err(|_| RuntimeError::McpRegistryUnavailable);
            #[cfg(not(windows))]
            let result =
                read_host_mcp_registry(&directory).map_err(|_| RuntimeError::StoreWorkerFailed);
            result
        })
        .await
    }

    pub(crate) async fn update_host_mcp(
        &self,
        edit: impl FnOnce(&Registry) -> Result<HostMcpChanges, RuntimeError> + Send + 'static,
    ) -> Result<(), RuntimeError> {
        let operation = self.begin_public_operation()?;
        #[cfg(not(windows))]
        let directory = self.host_mcp_directory()?;
        let runtime = self.clone();
        #[cfg(windows)]
        let pinned_root = super::host_mcp_registry::clone_pinned_data_root(self)
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        // A dropped UI observer cannot interrupt reconciliation after the file commits.
        tokio::spawn(async move {
            let _operation = operation;
            let _permit = runtime
                .inner
                .host_mcp_mutation_gate
                .acquire()
                .await
                .map_err(|_| RuntimeError::ShuttingDown)?;
            runtime.ensure_host_mcp_refresh_available()?;
            runtime
                .blocking_call(move || {
                    #[cfg(windows)]
                    let registry =
                        super::host_mcp_registry::read_host_mcp_registry_pinned(&pinned_root)
                            .map_err(|_| RuntimeError::McpRegistryUnavailable)?;
                    #[cfg(not(windows))]
                    let registry = read_registry(&directory)?;
                    let changes = edit(&registry)?;
                    #[cfg(windows)]
                    let result = super::host_mcp_registry::apply_host_mcp_changes_pinned(
                        &pinned_root,
                        &changes,
                        &registry,
                        || Ok(()),
                    );
                    #[cfg(not(windows))]
                    let result = apply_host_mcp_changes(&directory, &changes, &registry, || Ok(()));
                    result.map_err(|error| match error.kind() {
                        std::io::ErrorKind::AlreadyExists => RuntimeError::McpRegistryChanged,
                        _ => RuntimeError::StoreWorkerFailed,
                    })
                })
                .await?;
            runtime
                .refresh_host_mcp()
                .await
                .map_err(|_| RuntimeError::McpSavedRefreshFailed)
        })
        .await
        .map_err(|_| RuntimeError::StoreWorkerFailed)?
    }
}

#[cfg(not(windows))]
fn read_registry(directory: &std::path::Path) -> Result<Registry, RuntimeError> {
    read_host_mcp_registry(directory).map_err(|_| RuntimeError::StoreWorkerFailed)
}

fn revision(server: &Value) -> Result<String, RuntimeError> {
    let bytes = serde_json::to_vec(server).map_err(|_| RuntimeError::InvalidToolRegistration)?;
    Ok(ContentHash::sha256(&bytes).to_string())
}

fn matching_server<'a>(
    registry: &'a Registry,
    name: &str,
    expected: &str,
) -> Result<&'a Value, RuntimeError> {
    let server = registry.get(name).ok_or(RuntimeError::McpRegistryChanged)?;
    if revision(server)? != expected {
        return Err(RuntimeError::McpRegistryChanged);
    }
    Ok(server)
}

fn server_enabled(server: &Value) -> bool {
    server
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

fn summarize(
    name: String,
    server: &Value,
    status: HostMcpRecordedStatus,
    built_in: bool,
) -> Result<HostMcpSummary, RuntimeError> {
    let present = |field| server.get(field).is_some_and(|value| !value.is_null());
    let transport = match server.get("type") {
        None if server.is_object() => HostMcpTransport::Stdio,
        Some(value) if value.as_str() == Some("stdio") => HostMcpTransport::Stdio,
        Some(value) if value.as_str() == Some("http") => HostMcpTransport::Http,
        _ => HostMcpTransport::Unknown,
    };
    Ok(HostMcpSummary {
        name,
        transport,
        enabled: server_enabled(server),
        built_in,
        status,
        revision: revision(server)?,
        fields: HostMcpFieldPresence {
            command: present("command"),
            args: present("args"),
            cwd: present("cwd"),
            endpoint: present("url"),
            env: present("env"),
            headers: present("headers"),
        },
    })
}

fn is_builtin(name: &str, saved: &Registry) -> bool {
    matches!(name, "computer-use" | "browser-use")
        && saved
            .get(name)
            .is_none_or(|server| server.get("command").is_none() && server.get("url").is_none())
}

fn edited_server(
    name: &str,
    previous: Option<&Value>,
    edit: HostMcpEdit,
) -> Result<Value, RuntimeError> {
    let mut fields = previous
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let transport = match edit.transport {
        HostMcpTransport::Stdio => "stdio",
        HostMcpTransport::Http => "http",
        HostMcpTransport::Unknown => return Err(RuntimeError::InvalidToolRegistration),
    };
    fields.insert("type".into(), Value::String(transport.into()));
    fields.insert("enabled".into(), Value::Bool(edit.enabled));
    apply_field(&mut fields, "command", edit.command)?;
    apply_field(&mut fields, "args", edit.args)?;
    apply_field(&mut fields, "cwd", edit.cwd)?;
    apply_field(&mut fields, "url", edit.endpoint)?;
    apply_field(&mut fields, "env", edit.env)?;
    apply_field(&mut fields, "headers", edit.headers)?;
    let server = Value::Object(fields);
    if !validate_host_mcp_import(name, &server) {
        return Err(RuntimeError::InvalidToolRegistration);
    }
    Ok(server)
}

fn apply_field<T: Serialize>(
    fields: &mut Map<String, Value>,
    key: &str,
    change: McpFieldChange<T>,
) -> Result<(), RuntimeError> {
    match change {
        McpFieldChange::Preserve => {}
        McpFieldChange::Clear => {
            fields.remove(key);
        }
        McpFieldChange::Replace(value) => {
            fields.insert(
                key.into(),
                serde_json::to_value(value).map_err(|_| RuntimeError::InvalidToolRegistration)?,
            );
        }
    }
    Ok(())
}
