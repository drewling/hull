use std::{collections::BTreeMap, path::PathBuf};

use hull_core::ContentHash;
use hull_mcp::SessionKey;
use serde::Serialize;
use serde_json::{Map, Value};

use crate::{
    HostMcpCallOutcome, HostMcpEdit, HostMcpFieldPresence, HostMcpRecordedStatus, HostMcpSummary,
    HostMcpTestFailure, HostMcpTestResult, HostMcpTransport, McpFieldChange, Runtime, RuntimeError,
    host_mcp_registry::{HostMcpChanges, apply_host_mcp_changes, read_host_mcp_registry},
    project_mcp_config::{parse_host_mcp_server, transport, validate_host_mcp_import},
};

type Registry = BTreeMap<String, Value>;

impl Runtime {
    /// Reads host server metadata without exposing configuration values.
    ///
    /// # Errors
    /// Returns a redacted error when the registry or recorded status is unavailable.
    pub async fn host_mcp_servers(&self) -> Result<Vec<HostMcpSummary>, RuntimeError> {
        self.host_mcp_connected().await;
        self.host_mcp_summaries().await
    }

    /// The same list without waiting: a server still connecting reads as not observed.
    pub(crate) async fn host_mcp_summaries(&self) -> Result<Vec<HostMcpSummary>, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let _permit = self
            .inner
            .host_mcp_mutation_gate
            .acquire()
            .await
            .map_err(|_| RuntimeError::ShuttingDown)?;
        let directory = self.host_mcp_directory()?;
        let saved_registry = self
            .blocking_call(move || read_registry(&directory))
            .await?;
        let registry = crate::project_mcp_config::with_builtin_mcp_servers(saved_registry.clone());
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
                let session = host
                    .sessions
                    .iter()
                    .find(|session| session.key().server() == name && server_enabled(&server));
                let failure = failures
                    .get(&None)
                    .and_then(|entries| entries.iter().find(|entry| entry.server == name))
                    .filter(|_| session.is_none() && server_enabled(&server));
                let status = if session.is_some() {
                    HostMcpRecordedStatus::ToolsListed
                } else if let Some(failure) = failure {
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
                    failure
                        .filter(|_| status == HostMcpRecordedStatus::Skipped)
                        .map(|failure| failure.reason.clone()),
                    session.map_or(HostMcpCallOutcome::Unknown, |session| {
                        session.last_call_outcome()
                    }),
                    is_builtin(&name, &saved_registry),
                )
            })
            .collect()
    }

    /// Connects to a saved or built-in host server once, even if disabled, and lists the tools
    /// seats would get. Enabled servers use the same live session and catalogue as seats.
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
        let registry_dir = directory.clone();
        let mut server = self
            .blocking_call(move || read_registry(&registry_dir))
            .await
            .map(crate::project_mcp_config::with_builtin_mcp_servers)?
            .remove(&name)
            .ok_or(RuntimeError::McpRegistryChanged)?;
        let saved_enabled = server_enabled(&server);
        if !saved_enabled {
            server
                .as_object_mut()
                .ok_or(RuntimeError::McpRegistryChanged)?
                .insert("enabled".into(), Value::Bool(true));
        }
        #[cfg(target_os = "macos")]
        if name == "computer-use" {
            crate::project_mcp_config::request_screen_access(&server);
        }
        let environment = self.inner.shell_environment.current();
        let registration = match parse_host_mcp_server(
            &name,
            &server,
            environment.as_ref().map_or(&[], |shell| shell.values()),
        ) {
            Ok(Some(registration)) => registration,
            Ok(None) => return Err(RuntimeError::McpRegistryChanged),
            Err(error) => {
                return Ok(HostMcpTestResult::Failed(
                    HostMcpTestFailure::InvalidConfig(error.reason()),
                ));
            }
        };
        if saved_enabled {
            if let Some(tools) = self.live_host_mcp_tools(&registration.key)? {
                return Ok(HostMcpTestResult::Connected(tools));
            }
            self.connect_if_not_live(&registration.key).await?;
            return Ok(self.live_host_mcp_tools(&registration.key)?.map_or(
                HostMcpTestResult::Failed(HostMcpTestFailure::CouldNotConnect),
                HostMcpTestResult::Connected,
            ));
        }
        // Disabled servers are deliberately tested in an isolated session.
        let connected = crate::tools::connect_with_timeout(
            registration,
            environment.as_ref(),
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
                HostMcpTestResult::Connected(tools)
            }
            Err(failure) => HostMcpTestResult::Failed(failure),
        })
    }

    /// Returns the catalogue that agents would use when this configured server is already live.
    fn live_host_mcp_tools(&self, key: &SessionKey) -> Result<Option<Vec<String>>, RuntimeError> {
        let context = self
            .inner
            .host_mcp
            .read()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        let Some(session) = context
            .sessions
            .iter()
            .find(|session| session.key() == key && !session.is_lost())
        else {
            return Ok(None);
        };
        let mut tools: Vec<_> = context
            .tools
            .iter()
            .filter(|(_, tool)| {
                matches!(&tool.backend, crate::ToolBackend::Mcp { project: None, session: owner, .. } if std::sync::Arc::ptr_eq(owner, session))
            }).map(|(name, _)| name.clone())
            .collect();
        tools.sort();
        Ok(Some(tools))
    }

    async fn connect_if_not_live(&self, key: &SessionKey) -> Result<(), RuntimeError> {
        if self.live_host_mcp_tools(key)?.is_some() {
            return Ok(());
        }
        let permit = self
            .inner
            .host_mcp_mutation_gate
            .acquire()
            .await
            .map_err(|_| RuntimeError::ShuttingDown)?;
        // Another change may have connected it while this waited for the gate.
        if self.live_host_mcp_tools(key)?.is_some() {
            return Ok(());
        }
        self.refresh_host_mcp()
            .await
            .map_err(|_| RuntimeError::McpSavedRefreshFailed)?;
        drop(permit);
        self.host_mcp_connected().await;
        Ok(())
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
            // A switch without a server is not listed, so it must not hold its name either.
            let target_expected = target_expected.or_else(|| {
                registry
                    .get(&name)
                    .filter(|server| crate::project_mcp_config::is_builtin_switch(server))
                    .cloned()
            });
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
            let registry_dir = directory.clone();
            let server = runtime
                .blocking_call(move || read_registry(&registry_dir))
                .await?
                .remove(&name)
                .ok_or(RuntimeError::McpRegistryChanged)?;
            let environment = runtime.inner.shell_environment.current();
            let variables = environment.as_ref().map_or(&[][..], |shell| shell.values());
            let Ok(Some(crate::McpServerRegistration {
                transport: crate::McpTransportConfig::StreamableHttp { endpoint, .. },
                ..
            })) = parse_host_mcp_server(&name, &server, variables)
            else {
                return Err(RuntimeError::McpRegistryChanged);
            };
            hull_mcp::sign_in(
                &endpoint,
                &crate::host_mcp_lifecycle::auth_directory(&directory),
                crate::auth::launch_browser,
            )
            .await
            .map_err(|_| RuntimeError::McpSignInFailed)?;
            let permit = runtime
                .inner
                .host_mcp_mutation_gate
                .acquire()
                .await
                .map_err(|_| RuntimeError::ShuttingDown)?;
            // An attempt started before sign-in would report it as still needed.
            runtime.abandon_connecting_host_mcp(|key| key.server() != name);
            runtime
                .refresh_host_mcp()
                .await
                .map_err(|_| RuntimeError::McpSavedRefreshFailed)?;
            drop(permit);
            runtime.host_mcp_connected().await;
            Ok(())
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
        #[cfg(target_os = "macos")]
        let enable_computer_use = enabled && name == "computer-use";
        self.update_host_mcp(move |registry| {
            // A built-in server has no `mcp.json` entry until its switch writes one.
            let listed = crate::project_mcp_config::with_builtin_mcp_servers(registry.clone());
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
        .await?;
        // Saving the switch reloads the servers, which starts the Perception install.
        #[cfg(target_os = "macos")]
        if enable_computer_use {
            let directory = self.host_mcp_directory()?;
            if let Some(server) = self
                .blocking_call(move || read_registry(&directory))
                .await
                .map(crate::project_mcp_config::with_builtin_mcp_servers)?
                .get("computer-use")
            {
                crate::project_mcp_config::request_screen_access(server);
            }
        }
        Ok(())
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

    pub(crate) async fn update_host_mcp(
        &self,
        edit: impl FnOnce(&Registry) -> Result<HostMcpChanges, RuntimeError> + Send + 'static,
    ) -> Result<(), RuntimeError> {
        let operation = self.begin_public_operation()?;
        let directory = self.host_mcp_directory()?;
        let runtime = self.clone();
        // A dropped UI observer cannot interrupt reconciliation after the file commits.
        tokio::spawn(async move {
            let _operation = operation;
            let permit = runtime
                .inner
                .host_mcp_mutation_gate
                .acquire()
                .await
                .map_err(|_| RuntimeError::ShuttingDown)?;
            runtime
                .blocking_call(move || {
                    let registry = read_registry(&directory)?;
                    let changes = edit(&registry)?;
                    apply_host_mcp_changes(&directory, &changes, &registry, || Ok(())).map_err(
                        |error| match error.kind() {
                            std::io::ErrorKind::AlreadyExists => RuntimeError::McpRegistryChanged,
                            _ => RuntimeError::StoreWorkerFailed,
                        },
                    )
                })
                .await?;
            runtime
                .refresh_host_mcp()
                .await
                .map_err(|_| RuntimeError::McpSavedRefreshFailed)?;
            drop(permit);
            runtime.host_mcp_connected().await;
            Ok(())
        })
        .await
        .map_err(|_| RuntimeError::StoreWorkerFailed)?
    }
}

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
    failure: Option<String>,
    last_call: HostMcpCallOutcome,
    built_in: bool,
) -> Result<HostMcpSummary, RuntimeError> {
    let present = |field| server.get(field).is_some_and(|value| !value.is_null());
    Ok(HostMcpSummary {
        name,
        transport: transport(server),
        enabled: server_enabled(server),
        built_in,
        status,
        failure,
        last_call,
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
    name == "computer-use"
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
