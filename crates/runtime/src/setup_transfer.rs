//! Moves a Hull setup to another Mac as one file: provider routes and models, shortcuts, skill
//! sources, user hooks and host MCP servers. Credentials, sign-ins and chat history never leave
//! the Mac: the file names the services to sign in to again instead.

use std::{
    collections::BTreeMap,
    io::Read as _,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{
    Runtime, RuntimeError,
    auth::AuthProvider,
    hooks::{HookSource, load_hook_files, redact_sensitive_text},
    host_config::{RouteEditor, initialize_host_provider_routes, write_atomically},
    host_mcp_registry::{HostMcpChanges, read_host_mcp_registry},
    skills::discovery::GitHubSkillRepositoryId,
};

const FORMAT_VERSION: u32 = 1;
const KEYMAP_FILE: &str = "keymap.json";
const HOOKS_FILE: &str = "hooks.json";
/// The route fields Hull reads. Anything else in `provider-routes.json` stays on this Mac.
const ROUTE_FIELDS: [&str; 15] = [
    "id",
    "provider_id",
    "credential_ref",
    "credential_route",
    "provider",
    "endpoint",
    "model",
    "enabled",
    "preset",
    "api_key_env",
    "auth",
    "effort",
    "max_output_tokens",
    "connect_timeout_seconds",
    "stream_idle_timeout_seconds",
];
const MCP_FIELDS: [&str; 9] = [
    "type", "command", "args", "env", "url", "headers", "cwd", "tools", "enabled",
];
const ROUTE_IDENTITY_FIELDS: [&str; 4] = ["provider_id", "provider", "endpoint", "auth"];
const ROUTE_CREDENTIAL_FIELDS: [&str; 3] = ["credential_ref", "credential_route", "api_key_env"];

/// The exported file. Each part keeps the shape of the file it came from.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SetupFile {
    hull_setup: u32,
    exported_at: hull_core::Timestamp,
    /// `provider-routes.json` with only the fields Hull reads.
    provider_routes: Option<Value>,
    /// `keymap.json`: action to chord, or `None` for an unbound action.
    shortcuts: BTreeMap<String, Option<String>>,
    skill_folders: Vec<PathBuf>,
    skill_repositories: Vec<GitHubSkillRepositoryId>,
    hooks: Vec<SetupHook>,
    /// `mcp.json` entries with every environment, header and URL parameter value emptied.
    mcp_servers: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SetupHook {
    pub event: String,
    pub matcher: Option<String>,
    pub command: String,
    pub timeout_seconds: u64,
}

/// What an export left out because it may hold a credential.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SetupExportSummary {
    /// `event` and `matcher` of each left-out hook.
    pub left_out_hooks: Vec<String>,
    pub left_out_mcp_servers: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SetupChange {
    Add,
    Replace,
    /// This Mac already has it; applying leaves it as it is.
    Same,
}

/// One provider model, the default model, a shortcut or a GitHub skill source.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SetupItem {
    pub name: String,
    pub detail: Option<String>,
    pub change: SetupChange,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SetupFolderUse {
    SkillSource,
    McpServer(String),
}

/// A folder from the other Mac. One that is missing here needs choosing before it is used.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SetupFolder {
    pub path: PathBuf,
    pub used_by: SetupFolderUse,
    pub exists: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SetupHookPreview {
    pub hook: SetupHook,
    pub change: SetupChange,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SetupValueKind {
    Environment,
    Header,
    UrlParameter,
    /// The argument after a credential-like flag; `name` is the flag.
    Argument,
}

/// Something an imported MCP server lacks before it can run on this Mac.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SetupMcpNeed {
    Value { kind: SetupValueKind, name: String },
    MissingCommand(PathBuf),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SetupMcpPreview {
    pub name: String,
    /// The command and arguments, or the URL, exactly as they would run.
    pub command: String,
    pub change: SetupChange,
    pub needs: Vec<SetupMcpNeed>,
}

/// A service whose sign-in or key stayed on the other Mac.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SetupSignIn {
    Account(AuthProvider),
    ApiKey { provider: String },
    ShellVariable { name: String },
    McpServer(String),
}

/// What applying a setup file would change. Hooks and MCP servers stay off unless the person turns
/// each one on in [`SetupImportChoices`].
#[derive(Clone, Debug)]
pub struct SetupImportPlan {
    file: SetupFile,
    pub providers: Vec<SetupItem>,
    pub shortcuts: Vec<SetupItem>,
    pub skill_repositories: Vec<SetupItem>,
    pub folders: Vec<SetupFolder>,
    pub hooks: Vec<SetupHookPreview>,
    pub mcp_servers: Vec<SetupMcpPreview>,
    pub sign_ins: Vec<SetupSignIn>,
}

impl SetupImportPlan {
    #[must_use]
    pub fn exported_at(&self) -> hull_core::Timestamp {
        self.file.exported_at
    }
}

/// The person's choices for one plan, index for index.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SetupImportChoices {
    /// The folder to use on this Mac for each of `plan.folders`; `None` leaves out what uses it.
    pub folders: Vec<Option<PathBuf>>,
    /// Hooks left off are not added: `hooks.json` has no off switch.
    pub enabled_hooks: Vec<bool>,
    /// Servers left off are saved turned off.
    pub enabled_mcp_servers: Vec<bool>,
}

impl SetupImportChoices {
    /// Keeps every folder that exists here and leaves every hook and MCP server off.
    #[must_use]
    pub fn for_plan(plan: &SetupImportPlan) -> Self {
        Self {
            folders: plan
                .folders
                .iter()
                .map(|folder| folder.exists.then(|| folder.path.clone()))
                .collect(),
            enabled_hooks: vec![false; plan.hooks.len()],
            enabled_mcp_servers: vec![false; plan.mcp_servers.len()],
        }
    }
}

impl Runtime {
    /// Writes this Mac's setup to `destination`, leaving out credentials and anything that may hold one.
    ///
    /// # Errors
    /// Returns an error when a configuration file or the destination cannot be read or written.
    pub async fn export_setup(
        &self,
        destination: PathBuf,
    ) -> Result<SetupExportSummary, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let data_dir = self.host_mcp_directory()?;
        let skill_folders = self.user_skill_folders().await?;
        let skill_repositories = self
            .github_skill_repositories()
            .await?
            .sources
            .into_iter()
            .map(|source| source.id)
            .collect();
        self.blocking_call(move || {
            let mut summary = SetupExportSummary::default();
            let file = SetupFile {
                hull_setup: FORMAT_VERSION,
                exported_at: hull_core::Timestamp::now(),
                provider_routes: exported_routes(&data_dir)?,
                shortcuts: read_shortcuts(&data_dir)?,
                skill_folders,
                skill_repositories,
                hooks: exported_hooks(&data_dir, &mut summary),
                mcp_servers: exported_mcp_servers(&data_dir, &mut summary)?,
            };
            let bytes =
                serde_json::to_vec_pretty(&file).map_err(|_| RuntimeError::SetupFileInvalid)?;
            write_atomically(&destination, &bytes).map_err(RuntimeError::SetupFileIo)?;
            Ok(summary)
        })
        .await
    }

    /// Reads a setup file and compares it with this Mac without changing anything.
    ///
    /// # Errors
    /// Returns [`RuntimeError::SetupFileInvalid`] for a file that is not a Hull setup file.
    pub async fn plan_setup_import(
        &self,
        source: PathBuf,
    ) -> Result<SetupImportPlan, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let data_dir = self.host_mcp_directory()?;
        let current_repositories: Vec<_> = self
            .github_skill_repositories()
            .await?
            .sources
            .into_iter()
            .map(|source| source.id)
            .collect();
        let current_folders = self.user_skill_folders().await?;
        self.blocking_call(move || {
            let file = read_setup_file(&source)?;
            plan(file, &data_dir, &current_repositories, &current_folders)
        })
        .await
    }

    /// Applies a plan with the person's choices. Items the plan marks [`SetupChange::Same`] are left alone.
    ///
    /// # Errors
    /// Returns an error when choices do not match the plan or a configuration cannot be written.
    /// Parts written before the failure stay; importing again skips them as unchanged.
    pub async fn apply_setup_import(
        &self,
        plan: SetupImportPlan,
        choices: SetupImportChoices,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        if choices.folders.len() != plan.folders.len()
            || choices.enabled_hooks.len() != plan.hooks.len()
            || choices.enabled_mcp_servers.len() != plan.mcp_servers.len()
        {
            return Err(RuntimeError::SetupFileInvalid);
        }
        let data_dir = self.host_mcp_directory()?;
        if let Some(routes) = plan.file.provider_routes.clone() {
            let runtime = self.clone();
            let directory = data_dir.clone();
            self.blocking_call(move || runtime.import_provider_routes(&directory, &routes))
                .await?;
        }
        let shortcuts = plan.file.shortcuts.clone();
        let directory = data_dir.clone();
        self.blocking_call(move || import_shortcuts(&directory, shortcuts))
            .await?;
        let chosen_folder = |path: &Path, used_by: &SetupFolderUse| {
            plan.folders
                .iter()
                .position(|folder| folder.path == path && &folder.used_by == used_by)
                .and_then(|index| choices.folders.get(index).cloned().flatten())
        };
        for path in &plan.file.skill_folders {
            if let Some(chosen) = chosen_folder(path, &SetupFolderUse::SkillSource) {
                match self
                    .register_skill_source(crate::SkillSourceScope::User, &chosen)
                    .await
                {
                    Ok(_) | Err(RuntimeError::SkillSourceConflict(_)) => {}
                    Err(error) => return Err(error),
                }
            }
        }
        for repository in &plan.file.skill_repositories {
            self.add_github_skill_repository(repository.canonical_name())
                .await?;
        }
        let hooks: Vec<_> = plan
            .hooks
            .iter()
            .zip(&choices.enabled_hooks)
            .filter(|(preview, enabled)| **enabled && preview.change != SetupChange::Same)
            .map(|(preview, _)| preview.hook.clone())
            .collect();
        if !hooks.is_empty() {
            let directory = data_dir.clone();
            self.blocking_call(move || import_hooks(&directory, &hooks))
                .await?;
        }
        let mut servers = BTreeMap::new();
        for (preview, enabled) in plan.mcp_servers.iter().zip(&choices.enabled_mcp_servers) {
            let Some(mut server) = plan.file.mcp_servers.get(&preview.name).cloned() else {
                continue;
            };
            if preview.change == SetupChange::Same {
                continue;
            }
            if let Some(cwd) = server.get("cwd").and_then(Value::as_str).map(PathBuf::from) {
                let Some(chosen) =
                    chosen_folder(&cwd, &SetupFolderUse::McpServer(preview.name.clone()))
                else {
                    continue;
                };
                server["cwd"] = chosen.to_string_lossy().into_owned().into();
            }
            server["enabled"] = (*enabled).into();
            servers.insert(preview.name.clone(), server);
        }
        if !servers.is_empty() {
            self.update_host_mcp(move |registry| {
                Ok(servers
                    .into_iter()
                    .map(|(name, server)| {
                        let current = registry.get(&name).cloned();
                        (name, (current, Some(server)))
                    })
                    .collect::<HostMcpChanges>())
            })
            .await?;
        }
        Ok(())
    }

    /// Adds or replaces the exported routes by ID and makes the exported default the default.
    /// A newly added or identity-changing route stays disabled until its credentials are configured
    /// on this Mac. Routes only on this Mac stay, since seats may still name them.
    fn import_provider_routes(&self, data_dir: &Path, routes: &Value) -> Result<(), RuntimeError> {
        let _writes = self
            .inner
            .provider_config_writes
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        let unavailable = |_| RuntimeError::ProviderConfigurationUnavailable;
        initialize_host_provider_routes(data_dir).map_err(unavailable)?;
        let mut editor = RouteEditor::open(data_dir).map_err(unavailable)?;
        let current = editor.routes_mut().map_err(unavailable)?;
        for route in routes["routes"].as_array().into_iter().flatten() {
            match current.iter_mut().find(|entry| entry["id"] == route["id"]) {
                Some(entry) => merge_imported_route(entry, route),
                None => current.push(imported_route_for_activation(route)),
            }
        }
        if let Some(default) = routes.get("default_route") {
            editor.document["default_route"] = default.clone();
        }
        editor.save().map_err(|_| RuntimeError::SetupFileInvalid)?;
        self.refresh_host_provider_routes_admitted(data_dir)
            .map_err(unavailable)?;
        Ok(())
    }
}

fn read_setup_file(source: &Path) -> Result<SetupFile, RuntimeError> {
    let file = std::fs::File::open(source).map_err(RuntimeError::SetupFileIo)?;
    let mut bytes = Vec::new();
    file.take(crate::MAX_PROJECT_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(RuntimeError::SetupFileIo)?;
    if bytes.len() > crate::MAX_PROJECT_FILE_BYTES {
        return Err(RuntimeError::SetupFileInvalid);
    }
    let file: SetupFile =
        serde_json::from_slice(&bytes).map_err(|_| RuntimeError::SetupFileInvalid)?;
    if file.hull_setup != FORMAT_VERSION
        || file
            .provider_routes
            .as_ref()
            .is_some_and(|routes| !routes["routes"].is_array())
        || file.mcp_servers.iter().any(|(name, server)| {
            !crate::project_mcp_config::valid_server_name(name) || !server.is_object()
        })
        || !file
            .skill_repositories
            .iter()
            .all(crate::skills::discovery::github::valid_repository_id)
        || file.hooks.iter().any(|hook| {
            crate::HookEvent::parse(&hook.event).is_none() || hook.command.trim().is_empty()
        })
    {
        return Err(RuntimeError::SetupFileInvalid);
    }
    Ok(file)
}

fn read_json(path: &Path) -> Result<Option<Value>, RuntimeError> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| RuntimeError::SetupConfigurationInvalid(path.to_path_buf())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(RuntimeError::SetupFileIo(error)),
    }
}

fn read_shortcuts(data_dir: &Path) -> Result<BTreeMap<String, Option<String>>, RuntimeError> {
    let path = data_dir.join(KEYMAP_FILE);
    read_json(&path)?
        .map(serde_json::from_value)
        .transpose()
        .map(Option::unwrap_or_default)
        .map_err(|_| RuntimeError::SetupConfigurationInvalid(path))
}

fn exported_routes(data_dir: &Path) -> Result<Option<Value>, RuntimeError> {
    let Some(document) = read_json(&crate::host_provider_routes_path(data_dir))? else {
        return Ok(None);
    };
    let routes = document["routes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(exported_route_fields)
        .collect();
    Ok(Some(serde_json::json!({
        "default_route": document["default_route"],
        "routes": Value::Array(routes),
    })))
}

/// Keeps fields known only on this Mac when a transferred route has the same ID.
fn merge_imported_route(destination: &mut Value, imported: &Value) {
    let imported = exported_route_fields(imported);
    let (Some(destination), Some(imported)) = (destination.as_object_mut(), imported.as_object())
    else {
        *destination = imported;
        return;
    };
    let identity_changed = ROUTE_IDENTITY_FIELDS
        .iter()
        .any(|field| destination.get(*field) != imported.get(*field));
    for field in ROUTE_FIELDS {
        if ROUTE_CREDENTIAL_FIELDS.contains(&field) || field == "enabled" {
            continue;
        }
        match imported.get(field) {
            Some(value) => {
                destination.insert(field.to_owned(), value.clone());
            }
            None => {
                destination.remove(field);
            }
        }
    }
    if identity_changed {
        for field in ROUTE_CREDENTIAL_FIELDS {
            destination.remove(field);
        }
        destination.insert("enabled".into(), Value::Bool(false));
    }
}

/// Imported routes cannot inherit this Mac's fallback credentials before they are configured here.
fn imported_route_for_activation(route: &Value) -> Value {
    let mut route = exported_route_fields(route);
    if let Some(fields) = route.as_object_mut() {
        for field in ROUTE_CREDENTIAL_FIELDS {
            fields.remove(field);
        }
        fields.insert("enabled".to_owned(), Value::Bool(false));
    }
    route
}

fn exported_route_fields(route: &Value) -> Value {
    let fields = route.as_object().into_iter().flatten();
    let mut route = fields
        .filter(|(key, _)| ROUTE_FIELDS.contains(&key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect::<Map<_, _>>();
    if let Some(Value::String(endpoint)) = route.get_mut("endpoint") {
        *endpoint = redact_url_values(endpoint);
    }
    Value::Object(route)
}

fn exported_hooks(data_dir: &Path, summary: &mut SetupExportSummary) -> Vec<SetupHook> {
    let config = load_hook_files(vec![(HookSource::UserHooks, data_dir.join(HOOKS_FILE))]);
    let mut hooks = Vec::new();
    for handler in config.handlers {
        let hook = SetupHook {
            event: handler.event.as_str().to_owned(),
            matcher: handler.matcher,
            command: handler.command,
            timeout_seconds: handler.timeout.as_secs(),
        };
        if command_holds_credential(&hook.command) || !is_simple_command(&hook.command) {
            summary.left_out_hooks.push(match &hook.matcher {
                Some(matcher) => format!("{} {matcher}", hook.event),
                None => hook.event,
            });
        } else {
            hooks.push(hook);
        }
    }
    hooks
}

/// Only copy commands whose arguments cannot carry values. Shell syntax and positional or inline
/// arguments may embed credentials without a name that the import review can ask to re-enter.
fn is_simple_command(command: &str) -> bool {
    let mut words = command.split_whitespace();
    let Some(program) = words.next() else {
        return false;
    };
    program.bytes().all(|byte| {
        byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b'/' | b':')
    }) && words.all(|argument| {
        let flag = argument.strip_prefix('-').unwrap_or_default();
        !flag.is_empty()
            && !argument.contains('=')
            && flag
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    })
}

fn exported_mcp_servers(
    data_dir: &Path,
    summary: &mut SetupExportSummary,
) -> Result<BTreeMap<String, Value>, RuntimeError> {
    let registry = read_host_mcp_registry(data_dir)
        .map_err(|_| RuntimeError::SetupConfigurationInvalid(data_dir.join("mcp.json")))?;
    let mut servers = BTreeMap::new();
    for (name, server) in registry {
        let Some(fields) = server.as_object() else {
            continue;
        };
        // A built-in server's entry is only its switch.
        if fields.get("command").is_none() && fields.get("url").is_none() {
            continue;
        }
        if fields
            .get("command")
            .and_then(Value::as_str)
            .is_some_and(command_holds_credential)
            || has_unclassifiable_arguments(fields)
        {
            summary.left_out_mcp_servers.push(name);
            continue;
        }
        servers.insert(name, without_secret_values(fields));
    }
    Ok(servers)
}

/// Positional and inline argument values may be credentials but have no trustworthy name to
/// present for re-entry, so omit that server rather than export a possibly sensitive value.
fn has_unclassifiable_arguments(fields: &Map<String, Value>) -> bool {
    fields
        .get("args")
        .and_then(Value::as_array)
        .is_some_and(|args| {
            args.iter().any(|argument| {
                argument
                    .as_str()
                    .is_none_or(|argument| !argument.starts_with('-') || argument.contains('='))
            })
        })
}

fn looks_sensitive(text: &str) -> bool {
    redact_sensitive_text(text) != text
}

/// Whether a shell command seems to carry a credential: a credential-like word with a value
/// (`TOKEN=…`, `Authorization: …`), a credential-like flag followed by a value, or a bearer token.
/// A credential-like name alone, such as `./scripts/check-secrets.sh`, does not count.
fn command_holds_credential(command: &str) -> bool {
    let words: Vec<&str> = command.split_whitespace().collect();
    command.to_ascii_lowercase().contains("bearer ")
        || words.iter().enumerate().any(|(index, word)| {
            looks_sensitive(word)
                && (word.contains('=')
                    || word.contains(':')
                    || (word.starts_with('-') && index + 1 < words.len()))
        })
}

/// Empties every value that commonly holds a credential, keeping its name so the other Mac can
/// ask for it: environment and header values, plus URL user info and parameters.
fn without_secret_values(fields: &Map<String, Value>) -> Value {
    let mut server: Map<_, _> = fields
        .iter()
        .filter(|(key, _)| MCP_FIELDS.contains(&key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    server.remove("enabled");
    for key in ["env", "headers"] {
        if let Some(Value::Object(values)) = server.get_mut(key) {
            for value in values.values_mut() {
                *value = Value::String(String::new());
            }
        }
    }
    if let Some(Value::String(url)) = server.get_mut("url") {
        *url = redact_url_values(url);
    }
    Value::Object(server)
}

/// Preserves a URL's host and query names while removing every value that can authenticate.
fn redact_url_values(url: &str) -> String {
    let Ok(mut parsed) = url::Url::parse(url) else {
        return String::new();
    };
    let names: Vec<String> = parsed
        .query_pairs()
        .map(|(name, _)| name.into_owned())
        .collect();
    if parsed.set_username("").is_err() || parsed.set_password(None).is_err() {
        return String::new();
    }
    parsed.set_fragment(None);
    if names.is_empty() {
        parsed.set_query(None);
    } else {
        parsed
            .query_pairs_mut()
            .clear()
            .extend_pairs(names.iter().map(|name| (name, "")));
    }
    parsed.into()
}

fn plan(
    file: SetupFile,
    data_dir: &Path,
    current_repositories: &[GitHubSkillRepositoryId],
    current_folders: &[PathBuf],
) -> Result<SetupImportPlan, RuntimeError> {
    let mut sign_ins = Vec::new();
    let providers = file
        .provider_routes
        .as_ref()
        .map(|routes| provider_items(routes, data_dir, &mut sign_ins))
        .transpose()?
        .unwrap_or_default();
    let current_shortcuts = read_shortcuts(data_dir)?;
    let shortcuts = file
        .shortcuts
        .iter()
        .map(|(action, chord)| SetupItem {
            name: action.clone(),
            detail: chord.clone(),
            change: change(
                current_shortcuts
                    .get(action)
                    .map(|current| current == chord),
            ),
        })
        .collect();
    let skill_repositories = file
        .skill_repositories
        .iter()
        .map(|repository| SetupItem {
            name: repository.canonical_name(),
            detail: None,
            change: if current_repositories.contains(repository) {
                SetupChange::Same
            } else {
                SetupChange::Add
            },
        })
        .collect();
    let mut folders: Vec<SetupFolder> = file
        .skill_folders
        .iter()
        .filter(|path| !current_folders.contains(path))
        .map(|path| SetupFolder {
            path: path.clone(),
            used_by: SetupFolderUse::SkillSource,
            exists: path.is_dir(),
        })
        .collect();
    let current_hooks = load_hook_files(vec![(HookSource::UserHooks, data_dir.join(HOOKS_FILE))]);
    let hooks = file
        .hooks
        .iter()
        .map(|hook| SetupHookPreview {
            hook: hook.clone(),
            change: if current_hooks.handlers.iter().any(|handler| {
                handler.event.as_str() == hook.event
                    && handler.matcher == hook.matcher
                    && handler.command == hook.command
            }) {
                SetupChange::Same
            } else {
                SetupChange::Add
            },
        })
        .collect();
    let registry = read_host_mcp_registry(data_dir)
        .map_err(|_| RuntimeError::SetupConfigurationInvalid(data_dir.join("mcp.json")))?;
    let mut mcp_servers = Vec::new();
    for (name, server) in &file.mcp_servers {
        let change = change(registry.get(name).map(|current| {
            let mut current = current.clone();
            if let Some(fields) = current.as_object_mut() {
                fields.remove("enabled");
            }
            &current == server
        }));
        if let Some(cwd) = server.get("cwd").and_then(Value::as_str) {
            let path = PathBuf::from(cwd);
            folders.push(SetupFolder {
                exists: path.is_dir(),
                path,
                used_by: SetupFolderUse::McpServer(name.clone()),
            });
        }
        if server.get("url").is_some() {
            sign_ins.push(SetupSignIn::McpServer(name.clone()));
        }
        mcp_servers.push(SetupMcpPreview {
            name: name.clone(),
            command: command_line(server),
            change,
            needs: mcp_needs(server),
        });
    }
    let mut unique_sign_ins = Vec::new();
    for sign_in in sign_ins {
        if !unique_sign_ins.contains(&sign_in) {
            unique_sign_ins.push(sign_in);
        }
    }
    Ok(SetupImportPlan {
        file,
        providers,
        shortcuts,
        skill_repositories,
        folders,
        hooks,
        mcp_servers,
        sign_ins: unique_sign_ins,
    })
}

fn change(same: Option<bool>) -> SetupChange {
    match same {
        None => SetupChange::Add,
        Some(true) => SetupChange::Same,
        Some(false) => SetupChange::Replace,
    }
}

fn provider_items(
    routes: &Value,
    data_dir: &Path,
    sign_ins: &mut Vec<SetupSignIn>,
) -> Result<Vec<SetupItem>, RuntimeError> {
    let current = read_json(&crate::host_provider_routes_path(data_dir))?.unwrap_or_default();
    let current_routes = current["routes"].as_array().cloned().unwrap_or_default();
    let mut items = Vec::new();
    for route in routes["routes"].as_array().into_iter().flatten() {
        let text = |key: &str| route.get(key).and_then(Value::as_str).map(str::to_owned);
        match text("auth").as_deref() {
            Some("openai_siwc") => sign_ins.push(SetupSignIn::Account(AuthProvider::OpenAi)),
            Some("anthropic_subscription_oauth") => {
                sign_ins.push(SetupSignIn::Account(AuthProvider::Anthropic));
            }
            _ => {}
        }
        if let Some(name) = text("api_key_env") {
            sign_ins.push(SetupSignIn::ShellVariable { name });
        } else if route
            .get("credential_ref")
            .is_some_and(|value| !value.is_null())
            && let Some(provider) = text("provider_id")
        {
            sign_ins.push(SetupSignIn::ApiKey { provider });
        }
        let existing = current_routes
            .iter()
            .find(|entry| entry["id"] == route["id"]);
        let same_route = existing.map(|entry| {
            ROUTE_FIELDS
                .iter()
                .all(|key| entry.get(key) == route.get(key))
        });
        items.push(SetupItem {
            name: text("model").unwrap_or_default(),
            detail: text("provider"),
            change: change(same_route),
        });
    }
    if let Some(default) = routes["default_route"].as_str() {
        let model = routes["routes"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|route| route["id"] == default)
            .and_then(|route| route["model"].as_str())
            .map(str::to_owned);
        items.push(SetupItem {
            name: "Default model".to_owned(),
            detail: model,
            change: change(
                current
                    .get("default_route")
                    .map(|current| current.as_str() == Some(default)),
            ),
        });
    }
    Ok(items)
}

fn command_line(server: &Value) -> String {
    if let Some(url) = server.get("url").and_then(Value::as_str) {
        return url.to_owned();
    }
    let mut parts = vec![server["command"].as_str().unwrap_or_default().to_owned()];
    parts.extend(
        server["args"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned),
    );
    parts.join(" ")
}

fn mcp_needs(server: &Value) -> Vec<SetupMcpNeed> {
    let mut needs = Vec::new();
    for (key, kind) in [
        ("env", SetupValueKind::Environment),
        ("headers", SetupValueKind::Header),
    ] {
        for (name, value) in server[key].as_object().into_iter().flatten() {
            if value.as_str().is_some_and(str::is_empty) {
                needs.push(SetupMcpNeed::Value {
                    kind,
                    name: name.clone(),
                });
            }
        }
    }
    if let Some(url) = server["url"]
        .as_str()
        .and_then(|url| url::Url::parse(url).ok())
    {
        needs.extend(
            url.query_pairs()
                .filter(|(_, value)| value.is_empty())
                .map(|(name, _)| SetupMcpNeed::Value {
                    kind: SetupValueKind::UrlParameter,
                    name: name.into_owned(),
                }),
        );
    }
    let args: Vec<&str> = server["args"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    for (index, arg) in args.iter().enumerate() {
        if let Some(flag) = arg.strip_suffix('=') {
            needs.push(SetupMcpNeed::Value {
                kind: SetupValueKind::Argument,
                name: flag.to_owned(),
            });
        } else if arg.is_empty() && index > 0 {
            needs.push(SetupMcpNeed::Value {
                kind: SetupValueKind::Argument,
                name: args[index - 1].to_owned(),
            });
        }
    }
    if let Some(command) = server["command"].as_str().map(Path::new)
        && command.is_absolute()
        && !command.is_file()
    {
        needs.push(SetupMcpNeed::MissingCommand(command.to_path_buf()));
    }
    needs
}

/// Overwrites the imported actions and keeps every other shortcut.
fn import_shortcuts(
    data_dir: &Path,
    shortcuts: BTreeMap<String, Option<String>>,
) -> Result<(), RuntimeError> {
    if shortcuts.is_empty() {
        return Ok(());
    }
    let mut current = read_shortcuts(data_dir)?;
    current.extend(shortcuts);
    let bytes = serde_json::to_vec_pretty(&current).map_err(|_| RuntimeError::SetupFileInvalid)?;
    write_atomically(&data_dir.join(KEYMAP_FILE), &bytes).map_err(RuntimeError::SetupFileIo)
}

/// Appends each hook to the user `hooks.json` as its own matcher group.
fn import_hooks(data_dir: &Path, hooks: &[SetupHook]) -> Result<(), RuntimeError> {
    let path = data_dir.join(HOOKS_FILE);
    let mut document = read_json(&path)?.unwrap_or_else(|| serde_json::json!({ "hooks": {} }));
    let events = document
        .get_mut("hooks")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| RuntimeError::SetupConfigurationInvalid(path.clone()))?;
    for hook in hooks {
        let groups = events
            .entry(hook.event.clone())
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
            .ok_or_else(|| RuntimeError::SetupConfigurationInvalid(path.clone()))?;
        let mut group = serde_json::json!({
            "hooks": [{
                "type": "command",
                "command": hook.command,
                "timeout": hook.timeout_seconds,
            }],
        });
        if let Some(matcher) = &hook.matcher {
            group["matcher"] = matcher.clone().into();
        }
        groups.push(group);
    }
    let bytes = serde_json::to_vec_pretty(&document).map_err(|_| RuntimeError::SetupFileInvalid)?;
    write_atomically(&path, &bytes).map_err(RuntimeError::SetupFileIo)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn matching_route_keeps_local_fields_but_requires_sign_in_after_identity_changes() {
        let mut destination = json!({
            "id": "default",
            "provider": "openai",
            "endpoint": "https://api.openai.com/v1",
            "credential_ref": "local-credential",
            "api_key_env": "OPENAI_API_KEY",
            "enabled": true,
            "local_setting": "keep",
            "effort": "high",
        });
        let imported = json!({
            "id": "default",
            "provider": "openai",
            "endpoint": "https://other.example/v1",
            "model": "gpt-5",
            "enabled": true,
        });

        merge_imported_route(&mut destination, &imported);

        assert_eq!(destination["local_setting"], "keep");
        assert!(destination.get("effort").is_none());
        assert!(destination.get("credential_ref").is_none());
        assert!(destination.get("api_key_env").is_none());
        assert_eq!(destination["enabled"], false);
    }

    #[test]
    fn matching_route_keeps_local_credential_binding() {
        let mut destination = json!({
            "id": "default",
            "provider": "openai",
            "api_key_env": "OPENAI_API_KEY",
            "enabled": true,
        });
        let imported = json!({
            "id": "default",
            "provider": "openai",
            "api_key_env": "IMPORTED_OPENAI_API_KEY",
            "enabled": true,
        });

        merge_imported_route(&mut destination, &imported);

        assert_eq!(destination["api_key_env"], "OPENAI_API_KEY");
        assert_eq!(destination["enabled"], true);
    }

    #[test]
    fn a_new_route_is_disabled_without_imported_credential_binding() {
        let route = imported_route_for_activation(&json!({
            "id": "new-route",
            "provider": "openai",
            "endpoint": "https://example.com/v1",
            "credential_ref": "source-key",
            "api_key_env": "OPENAI_API_KEY",
            "enabled": true,
        }));

        assert!(route.get("credential_ref").is_none());
        assert!(route.get("api_key_env").is_none());
        assert_eq!(route["enabled"], false);
    }

    #[test]
    fn repeated_import_does_not_enable_a_disabled_route() {
        let imported = json!({
            "id": "new-route",
            "provider": "openai",
            "endpoint": "https://example.com/v1",
            "enabled": true,
        });
        let mut destination = imported_route_for_activation(&imported);

        merge_imported_route(&mut destination, &imported);

        assert_eq!(destination["enabled"], false);
    }

    #[test]
    fn transfer_redacts_urls_and_omits_unclassified_mcp_arguments() {
        let route = exported_route_fields(&json!({
            "endpoint": "https://user:password@example.com/v1?token=value",
        }));
        assert_eq!(route["endpoint"], "https://example.com/v1?token=");

        let server = Map::from_iter([
            ("command".into(), json!("server")),
            ("args".into(), json!(["--verbose", "value"])),
            ("unknown".into(), json!("leave-out")),
        ]);
        assert!(has_unclassifiable_arguments(&server));
        let exported = without_secret_values(&server);
        assert!(exported.get("unknown").is_none());
    }

    #[test]
    fn hooks_only_export_simple_commands_with_flag_arguments() {
        assert!(is_simple_command("./scripts/check-secrets.sh --verbose"));
        assert!(!is_simple_command("./scripts/check-secrets.sh value"));
        assert!(!is_simple_command(
            "./scripts/check-secrets.sh --token=value"
        ));
        assert!(!is_simple_command(
            "./scripts/check-secrets.sh | tee output"
        ));
    }
}
