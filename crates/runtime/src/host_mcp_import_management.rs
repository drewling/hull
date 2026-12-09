use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

use hull_core::ProjectId;
use serde_json::Value;

use crate::{
    Runtime, RuntimeError,
    host_mcp_api::{
        HostMcpImportAction, HostMcpImportClassification, HostMcpImportDecision,
        HostMcpImportEntry, HostMcpImportPreview, HostMcpTransport,
    },
    host_mcp_import::{
        prepare_project_mcp_server, project_import_changes, read_project_mcp_import,
        valid_import_name,
    },
    project_root::BoundProjectRoot,
};

#[cfg(not(windows))]
use crate::host_mcp_registry::read_host_mcp_registry;

#[cfg(not(windows))]
use crate::host_mcp_registry::apply_host_mcp_changes;
#[cfg(windows)]
use crate::host_mcp_registry::apply_host_mcp_changes_pinned;

pub(super) struct PendingHostMcpImport {
    token: String,
    project: ProjectId,
    root: Arc<BoundProjectRoot>,
    source_bytes: Vec<u8>,
    source: BTreeMap<String, Value>,
    registry: BTreeMap<String, Value>,
}

impl Runtime {
    /// Previews a selected project's MCP entries without connecting to them.
    ///
    /// # Errors
    /// Returns an error if the project, source or host registry cannot be read.
    pub async fn preview_project_mcp_import(
        &self,
        project: ProjectId,
    ) -> Result<HostMcpImportPreview, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let _permit = self
            .inner
            .host_mcp_mutation_gate
            .acquire()
            .await
            .map_err(|_| RuntimeError::ShuttingDown)?;
        *self
            .inner
            .host_mcp_import_preview
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)? = None;
        let root = self.pin_registered_project_root(project).await?;
        self.verify_import_project(project, &root).await?;
        let directory = self.host_mcp_directory()?;
        #[cfg(windows)]
        let pinned_root = crate::host_mcp_registry::clone_pinned_data_root(self)
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        #[cfg(windows)]
        let _ = &directory;
        let source_root = root.clone();
        let (source_bytes, source, registry, entries) = self
            .blocking_call(move || {
                let (bytes, source) = read_project_mcp_import(&source_root)
                    .map_err(|_| RuntimeError::StoreWorkerFailed)?;
                #[cfg(windows)]
                let registry =
                    crate::host_mcp_registry::read_host_mcp_registry_pinned(&pinned_root)
                        .map_err(|_| RuntimeError::McpRegistryUnavailable)?;
                #[cfg(not(windows))]
                let registry = read_host_mcp_registry(&directory)
                    .map_err(|_| RuntimeError::StoreWorkerFailed)?;
                let entries = import_entries(&source_root, &source, &registry);
                Ok((bytes, source, registry, entries))
            })
            .await?;
        let token = hull_core::CommandId::new().to_string();
        let pending = PendingHostMcpImport {
            token: token.clone(),
            project,
            root,
            source_bytes,
            source,
            registry,
        };
        *self
            .inner
            .host_mcp_import_preview
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)? = Some(pending);
        Ok(HostMcpImportPreview { token, entries })
    }

    /// Applies explicit import decisions against the exact previewed source and registry.
    ///
    /// # Errors
    /// Returns an error if the preview is stale, a decision is invalid, or saving fails.
    pub async fn confirm_project_mcp_import(
        &self,
        token: String,
        decisions: Vec<HostMcpImportDecision>,
    ) -> Result<(), RuntimeError> {
        let operation = self.begin_public_operation()?;
        let runtime = self.clone();
        tokio::spawn(async move {
            let _operation = operation;
            let _permit = runtime
                .inner
                .host_mcp_mutation_gate
                .acquire()
                .await
                .map_err(|_| RuntimeError::ShuttingDown)?;
            runtime.ensure_host_mcp_refresh_available()?;
            let pending = {
                let mut preview = runtime
                    .inner
                    .host_mcp_import_preview
                    .lock()
                    .map_err(|_| RuntimeError::StoreWorkerFailed)?;
                if preview
                    .as_ref()
                    .is_none_or(|preview| preview.token != token)
                {
                    return Err(RuntimeError::InvalidToolRegistration);
                }
                preview
                    .take()
                    .ok_or(RuntimeError::InvalidToolRegistration)?
            };
            runtime
                .verify_import_project(pending.project, &pending.root)
                .await?;
            let directory = runtime.host_mcp_directory()?;
            #[cfg(windows)]
            let pinned_root = Some(
                crate::host_mcp_registry::clone_pinned_data_root(&runtime)
                    .map_err(|_| RuntimeError::StoreWorkerFailed)?,
            );
            #[cfg(not(windows))]
            let pinned_root = None;
            let changed = runtime
                .blocking_call(move || apply_import(directory, pinned_root, pending, decisions))
                .await?;
            if changed {
                runtime
                    .refresh_host_mcp()
                    .await
                    .map_err(|_| RuntimeError::McpSavedRefreshFailed)?;
            }
            Ok(())
        })
        .await
        .map_err(|_| RuntimeError::StoreWorkerFailed)?
    }

    async fn verify_import_project(
        &self,
        project: ProjectId,
        root: &Arc<BoundProjectRoot>,
    ) -> Result<(), RuntimeError> {
        let registered = self.bound_project_root(project).await?;
        let roster = self.project_roster_internal(project, 1).await?;
        if !Arc::ptr_eq(&registered, root)
            || roster.project.root != root.path()
            || self.project_is_archived(project).await?
        {
            return Err(RuntimeError::ProjectRootChanged);
        }
        Ok(())
    }
}

fn import_entries(
    root: &BoundProjectRoot,
    source: &BTreeMap<String, Value>,
    registry: &BTreeMap<String, Value>,
) -> Vec<HostMcpImportEntry> {
    source
        .iter()
        .enumerate()
        .map(|(index, (name, value))| {
            let valid_name = valid_import_name(name) && name.trim() == name;
            let prepared = prepare_project_mcp_server(root, value).ok();
            let valid = valid_name
                && prepared.as_ref().is_some_and(|value| {
                    crate::project_mcp_config::validate_host_mcp_import(name, value)
                });
            let transport = match value.as_object().map(|server| server.get("type")) {
                Some(None | Some(Value::Null)) if valid => HostMcpTransport::Stdio,
                Some(Some(Value::String(kind))) if kind == "stdio" => HostMcpTransport::Stdio,
                Some(Some(Value::String(kind))) if kind == "http" => HostMcpTransport::Http,
                _ => HostMcpTransport::Unknown,
            };
            let classification = if !valid {
                HostMcpImportClassification::Invalid
            } else if let Some(existing) = registry.get(name) {
                if prepared.as_ref() == Some(existing) {
                    HostMcpImportClassification::Identical
                } else {
                    HostMcpImportClassification::Conflict
                }
            } else {
                HostMcpImportClassification::New
            };
            let display_name = if valid_name {
                name.clone()
            } else {
                let mut label = format!("Invalid server {}", index + 1);
                while source.contains_key(&label) {
                    label.push('_');
                }
                label
            };
            HostMcpImportEntry {
                name: display_name,
                transport,
                classification,
                cwd_display: (valid && transport == HostMcpTransport::Stdio).then(|| {
                    root.path()
                        .to_string_lossy()
                        .chars()
                        .filter(|ch| {
                            !ch.is_control()
                                && !matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                        })
                        .collect()
                }),
            }
        })
        .collect()
}

fn apply_import(
    directory: PathBuf,
    pinned_root: Option<std::fs::File>,
    pending: PendingHostMcpImport,
    decisions: Vec<HostMcpImportDecision>,
) -> Result<bool, RuntimeError> {
    #[cfg(windows)]
    let _ = &directory;
    #[cfg(not(windows))]
    let _ = &pinned_root;
    if decisions.iter().any(|decision| {
        decision.action != HostMcpImportAction::Skip
            && (!valid_import_name(&decision.source_name)
                || decision.source_name.trim() != decision.source_name)
    }) {
        return Err(RuntimeError::InvalidToolRegistration);
    }
    let changes = project_import_changes(
        &pending.root,
        &pending.source,
        &pending.registry,
        &decisions,
        |name, value| {
            name.trim() == name && crate::project_mcp_config::validate_host_mcp_import(name, value)
        },
    )
    .map_err(|_| RuntimeError::InvalidToolRegistration)?;
    if changes.is_empty() {
        return Ok(false);
    }
    let validate_source = || {
        let (bytes, _) = read_project_mcp_import(&pending.root)?;
        if bytes != pending.source_bytes {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "project MCP source changed",
            ));
        }
        Ok(())
    };
    #[cfg(windows)]
    let save_result = apply_host_mcp_changes_pinned(
        pinned_root
            .as_ref()
            .ok_or(RuntimeError::StoreWorkerFailed)?,
        &changes,
        &pending.registry,
        validate_source,
    );
    #[cfg(not(windows))]
    let save_result =
        apply_host_mcp_changes(&directory, &changes, &pending.registry, validate_source);
    save_result.map_err(|error| match error.kind() {
        std::io::ErrorKind::AlreadyExists => RuntimeError::InvalidToolRegistration,
        _ => RuntimeError::StoreWorkerFailed,
    })?;
    Ok(true)
}
