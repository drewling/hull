use crate::runtime_error::RuntimeStoreFailure;
use crate::{Runtime, RuntimeError};
use hull_core::{
    ContentHash, Message, ProjectId, ProjectRelativePath, Role, SeatId, SourceRevision,
};
use hull_core::{ProjectFolders, ProjectRecord};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

mod generation;
mod instruction_file;
pub(super) use generation::prepare_generation_instructions;
use instruction_file::read_instruction_file;

/// Instructions from every file together, a memory bound rather than a model limit: a
/// repository's instruction files fit many times over.
pub const MAX_INSTRUCTION_BYTES: usize = 1024 * 1024;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PromptContextOptions {
    /// Replaces the built-in base layer for this inspection only.
    pub system_prompt: Option<String>,
    /// Appends to the selected base layer for this inspection only.
    pub append_system_prompt: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptLayerKind {
    Base,
    /// The seat's persistent role prompt, edited in Hull.
    SeatRole,
    Seat,
    Skills,
    GlobalInstructions,
    ProjectInstructions,
    Environment,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum TokenMeasurement {
    Unavailable { reason: String },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PromptContextLayer {
    pub kind: PromptLayerKind,
    pub source: Option<PathBuf>,
    pub content: String,
    pub truncated: bool,
    pub token_measurement: TokenMeasurement,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PromptContextSnapshot {
    /// New-turn system prompt projection. Conversation history and tool-schema payloads are separate.
    pub layers: Vec<PromptContextLayer>,
    pub combined_prompt: String,
    pub diagnostics: Vec<String>,
    /// Display metadata only. The role is not promoted to a new system instruction.
    pub seat_role_metadata: String,
}

#[derive(Debug)]
pub(crate) struct LoadedPromptInstructions {
    pub layers: Vec<PromptContextLayer>,
    pub diagnostics: Vec<String>,
}

#[derive(Debug)]
struct LoadedText {
    path: PathBuf,
    text: String,
    truncated: bool,
}

impl Runtime {
    /// Projects the stable system-prompt layers for a fresh turn without contacting a provider.
    ///
    /// # Errors
    /// Returns an error when the project or seat cannot be authorized, or a pinned instruction
    /// source is missing, unreadable, changed, or malformed.
    pub async fn prompt_context(
        &self,
        project: ProjectId,
        seat: SeatId,
        options: PromptContextOptions,
    ) -> Result<PromptContextSnapshot, RuntimeError> {
        let seat_record = self
            .store_call(move |store| store.project_seat(project, seat))
            .await
            .map_err(|error| match error {
                RuntimeError::Store(RuntimeStoreFailure(hull_store::StoreError::Team(
                    hull_store::TeamErrorKind::SeatNotFound,
                ))) => RuntimeError::PromptContextSeatUnavailable,
                error => error,
            })?;
        let role_prompt = self
            .store_call(move |store| store.seat_role_prompt(Some(project), seat))
            .await?;
        let base = options
            .system_prompt
            .unwrap_or_else(|| super::DEFAULT_SEAT_SYSTEM_PROMPT.to_owned());
        let base = match options.append_system_prompt {
            Some(append) if !append.is_empty() => format!("{base}\n\n{append}"),
            _ => base,
        };
        let instructions = self
            .project_instruction_layers(project, seat, base, role_prompt)
            .await?;
        let layers = instructions.layers;
        let combined_prompt = layers
            .iter()
            .filter(|item| !item.content.is_empty())
            .map(|item| item.content.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        let mut diagnostics = instructions.diagnostics;
        diagnostics.push(
            "Tool and MCP schemas are sent separately from this text projection and are not token-counted here.".into(),
        );
        diagnostics.push(
            "System prompt overrides supplied to this inspection affect the preview only; generation continues to use the Runtime base prompt.".into(),
        );
        Ok(PromptContextSnapshot {
            layers,
            combined_prompt,
            diagnostics,
            seat_role_metadata: seat_record.role.clone(),
        })
    }

    async fn project_instruction_layers(
        &self,
        project: ProjectId,
        seat: SeatId,
        base: String,
        role_prompt: Option<String>,
    ) -> Result<LoadedPromptInstructions, RuntimeError> {
        let roster = self.project_roster_internal(project, 1).await?;
        let project_root = project_root(self, &roster.project).await?;
        let (folders, working_directory) =
            self.resolved_seat_working_directory(project, seat).await?;
        let seat_source = self.seat_instruction_source(project, seat).await?;
        let data_dir = self.global_instructions_dir();
        let mut instructions = load_prompt_instructions(
            Some(project_root.as_path()),
            Some((
                folder_root(&folders, &working_directory),
                &working_directory,
            )),
            data_dir.as_deref(),
            seat_source.as_ref(),
        )
        .await?;
        if let Some(text) = role_prompt {
            instructions
                .layers
                .insert(0, layer(PromptLayerKind::SeatRole, None, text, false));
        }
        let skill_index = self
            .skill_model_index(Some(project))
            .await
            .filter(|value| !value.is_empty());
        instructions.layers = ordered_layers(
            layer(PromptLayerKind::Base, None, base, false),
            instructions.layers,
            skill_index,
            Some(environment_layer(&folders, &working_directory, &project_root).await),
        );
        Ok(instructions)
    }

    async fn seat_instruction_source(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<Option<SourceRevision>, RuntimeError> {
        self.store_call(move |store| store.portable_seat_source(project, seat))
            .await
    }

    /// The project's folders and the folder a seat works in: its saved working directory, else
    /// the registered root.
    pub async fn resolved_seat_working_directory(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<(ProjectFolders, PathBuf), RuntimeError> {
        let (folders, preference) = self.seat_folders(project, seat).await?;
        let working_directory = resolve_working_directory(&folders, preference.as_ref()).await?;
        Ok((folders, working_directory))
    }

    /// The folders a seat works in: the project's folders, with the root replaced by the seat's
    /// own Git worktree when it has one. Also returns its saved working directory.
    ///
    /// # Errors
    /// Returns the store error when the project or seat cannot be read.
    pub async fn seat_folders(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<(ProjectFolders, Option<ProjectRelativePath>), RuntimeError> {
        let (folders, preference) = self
            .store_call(move |store| {
                Ok((
                    store.project_folders(project)?,
                    store.seat_working_directory(project, seat)?,
                ))
            })
            .await?;
        let folders = match preference.checkout {
            // Creation stores the canonical checkout. Validate the selected directory on use.
            Some(worktree) => folders.with_root_at(worktree),
            None => folders,
        };
        Ok((folders, preference.path))
    }
}

fn ordered_layers(
    base: PromptContextLayer,
    instructions: Vec<PromptContextLayer>,
    skill_index: Option<String>,
    environment: Option<String>,
) -> Vec<PromptContextLayer> {
    let mut ordered = vec![base];
    let (seat, rest): (Vec<_>, Vec<_>) = instructions
        .into_iter()
        .partition(|item| matches!(item.kind, PromptLayerKind::SeatRole | PromptLayerKind::Seat));
    ordered.extend(seat);
    let mut instructions = rest;
    if let Some(skill_index) = skill_index {
        ordered.push(layer(PromptLayerKind::Skills, None, skill_index, false));
    }
    ordered.append(&mut instructions);
    if let Some(environment) = environment {
        ordered.push(layer(
            PromptLayerKind::Environment,
            None,
            environment,
            false,
        ));
    }
    ordered
}

/// `working_directory` pairs the seat's folder with the project folder that contains it, which
/// bounds the layered `AGENTS.md` walk.
pub(crate) async fn load_prompt_instructions(
    project_root: Option<&Path>,
    working_directory: Option<(&Path, &Path)>,
    user_data_dir: Option<&Path>,
    seat_source: Option<&SourceRevision>,
) -> Result<LoadedPromptInstructions, RuntimeError> {
    let root = match project_root {
        Some(root) => Some(root.to_path_buf()),
        None if seat_source.is_some() => return Err(RuntimeError::ContextSourceUnavailable),
        None => None,
    };
    let mut layers = Vec::new();
    let mut diagnostics = Vec::new();
    let mut loading = InstructionLoading::default();

    if let Some(source) = seat_source {
        let loaded = load_project_instruction_source(
            root.as_deref()
                .ok_or(RuntimeError::ContextSourceUnavailable)?,
            &source.path,
            &source.content_hash,
            &mut loading,
        )
        .await?;
        if loaded.truncated {
            diagnostics.push(truncation_diagnostic(&loaded.path));
        }
        layers.push(layer(
            PromptLayerKind::Seat,
            Some(loaded.path),
            loaded.text,
            loaded.truncated,
        ));
    }

    if let Some(data_dir) = user_data_dir {
        let path = data_dir.join("AGENTS.md");
        if path_exists(&path).await? {
            let boundary = tokio::fs::canonicalize(data_dir)
                .await
                .map_err(context_source_error)?;
            if let Some(loaded) = load_instruction_path(&path, &boundary, &mut loading).await? {
                if loaded.truncated {
                    diagnostics.push(truncation_diagnostic(&loaded.path));
                }
                layers.push(layer(
                    PromptLayerKind::GlobalInstructions,
                    Some(loaded.path),
                    loaded.text,
                    loaded.truncated,
                ));
            }
        }
    } else {
        diagnostics.push(
            "Global Hull instructions unavailable: Runtime has no effective host data directory."
                .into(),
        );
    }

    if let Some((folder, working_directory)) = working_directory {
        // A project may include folders outside its registered root. Their local instructions
        // layer on top of the registered root's shared instructions, rather than replacing them.
        if let Some(project_root) = project_root
            && folder != project_root
        {
            append_project_instruction_layers(
                project_root,
                project_root,
                &mut loading,
                &mut layers,
                &mut diagnostics,
            )
            .await?;
        }
        append_project_instruction_layers(
            folder,
            working_directory,
            &mut loading,
            &mut layers,
            &mut diagnostics,
        )
        .await?;
    }
    Ok(LoadedPromptInstructions {
        layers,
        diagnostics,
    })
}

async fn append_project_instruction_layers(
    root: &Path,
    working_directory: &Path,
    loading: &mut InstructionLoading,
    layers: &mut Vec<PromptContextLayer>,
    diagnostics: &mut Vec<String>,
) -> Result<(), RuntimeError> {
    let mut directories = working_directory
        .ancestors()
        .take_while(|directory| directory.starts_with(root))
        .map(Path::to_path_buf)
        .collect::<Vec<_>>();
    directories.reverse();
    if directories.first().map(PathBuf::as_path) != Some(root) {
        return Err(RuntimeError::ContextSourceUnavailable);
    }
    for directory in directories {
        let agents = directory.join("AGENTS.md");
        let claude = directory.join("CLAUDE.md");
        let agents_exists = path_exists(&agents).await?;
        let claude_exists = path_exists(&claude).await?;
        let selected = if agents_exists {
            if claude_exists {
                diagnostics.push(format!(
                    "{} is ignored because {} is present and takes precedence.",
                    claude.display(),
                    agents.display()
                ));
            }
            Some(agents)
        } else if claude_exists {
            Some(claude)
        } else {
            None
        };
        if let Some(path) = selected
            && let Some(loaded) = load_instruction_path(&path, root, loading).await?
        {
            if loaded.truncated {
                diagnostics.push(truncation_diagnostic(&loaded.path));
            }
            layers.push(layer(
                PromptLayerKind::ProjectInstructions,
                Some(loaded.path),
                loaded.text,
                loaded.truncated,
            ));
        }
    }
    Ok(())
}

pub(super) fn system_messages(
    layers: impl IntoIterator<Item = PromptContextLayer>,
) -> Vec<Message> {
    layers
        .into_iter()
        .filter(|item| !item.content.is_empty())
        .map(|item| Message::from_text(Role::System, item.content))
        .collect()
}

/// Checks the provider's separate system-instruction field against the exact messages that will
/// be dispatched. Only source files are named because Hull's own prompt and saved role remain.
pub(super) fn system_instruction_limit_error(
    messages: &[Message],
    layers: &[PromptContextLayer],
    limit: usize,
) -> Option<RuntimeError> {
    let text_blocks = messages
        .iter()
        .filter(|message| message.role() == Role::System)
        .flat_map(Message::content)
        .filter_map(|block| match block {
            hull_core::ContentBlock::Text { text } => Some(text),
            _ => None,
        })
        .collect::<Vec<_>>();
    let bytes = text_blocks
        .iter()
        .map(|text| text.len())
        .sum::<usize>()
        .saturating_add(text_blocks.len().saturating_sub(1));
    let files = layers
        .iter()
        .filter_map(|layer| layer.source.as_ref())
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    (bytes > limit).then(|| RuntimeError::SystemInstructionsExceedLimit {
        detail: if files.is_empty() {
            "Clear earlier system context or shorten saved instructions.".into()
        } else {
            format!("Shorten {files}.")
        },
        limit,
    })
}

/// Only recount after a failed turn. History, tool definitions and the skill index
/// must not be blamed on the user's instruction files.
pub(super) async fn instruction_budget_error(
    layers: Vec<PromptContextLayer>,
    mut count: crate::context_compaction::CountRequest,
    budget: u32,
    cancellation: tokio_util::sync::CancellationToken,
) -> Option<RuntimeError> {
    let mut files = Vec::new();
    count.messages = system_messages(layers.into_iter().filter(|layer| {
        if let Some(path) = &layer.source
            && !layer.content.is_empty()
        {
            files.push(path.display().to_string());
            true
        } else {
            false
        }
    }));
    let size = crate::context_compaction::count_request_input(count, cancellation)
        .await
        .ok()?;
    (size.tokens > budget).then(|| RuntimeError::InstructionsExceedBudget {
        files: files.join(", "),
        budget,
        tokens: size.tokens,
        estimate: if size.counted { "" } else { "about " },
    })
}

fn layer(
    kind: PromptLayerKind,
    source: Option<PathBuf>,
    content: String,
    truncated: bool,
) -> PromptContextLayer {
    PromptContextLayer {
        kind,
        source,
        content,
        truncated,
        token_measurement: TokenMeasurement::Unavailable {
            reason: "No exact local tokenizer is configured; this local inspection does not send prompt content to a provider.".into(),
        },
    }
}

pub(crate) async fn project_root(
    runtime: &Runtime,
    project: &ProjectRecord,
) -> Result<PathBuf, RuntimeError> {
    let root = project.root.clone();
    runtime
        .blocking_call(move || {
            hull_store::validate_project_root(&root)
                .map_err(|_| RuntimeError::ProjectRootChanged)?;
            Ok(root)
        })
        .await
}

async fn path_exists(path: &Path) -> Result<bool, RuntimeError> {
    match tokio::fs::metadata(path).await {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(context_source_error(error)),
    }
}

/// What the instruction files loaded so far hold: their bytes, and each file's identity, so a file
/// reached by two paths (a symlink, or one folder inside another) loads once.
#[derive(Default)]
struct InstructionLoading {
    bytes: usize,
    files: HashSet<(u64, u64)>,
}

impl InstructionLoading {
    /// Records the file at `canonical`; false when it is already loaded.
    async fn first_load(&mut self, canonical: &Path) -> Result<bool, RuntimeError> {
        let metadata = tokio::fs::metadata(canonical)
            .await
            .map_err(context_source_error)?;
        Ok(self.files.insert((metadata.dev(), metadata.ino())))
    }
}

async fn load_instruction_path(
    path: &Path,
    boundary: &Path,
    loading: &mut InstructionLoading,
) -> Result<Option<LoadedText>, RuntimeError> {
    let canonical = match tokio::fs::canonicalize(path).await {
        Ok(path) => path,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(context_source_error(error)),
    };
    if !canonical.starts_with(boundary) {
        return Err(RuntimeError::ContextSourceUnavailable);
    }
    if !loading.first_load(&canonical).await? {
        return Ok(None);
    }
    read_instruction_file(canonical, None, &mut loading.bytes)
        .await
        .map(Some)
}

async fn load_project_instruction_source(
    root: &Path,
    relative: &hull_core::ProjectRelativePath,
    expected_hash: &ContentHash,
    loading: &mut InstructionLoading,
) -> Result<LoadedText, RuntimeError> {
    let candidate = root.join(relative.as_str());
    let canonical = tokio::fs::canonicalize(candidate)
        .await
        .map_err(context_source_error)?;
    if !canonical.starts_with(root) {
        return Err(RuntimeError::ContextSourceUnavailable);
    }
    loading.first_load(&canonical).await?;
    read_instruction_file(canonical, Some(expected_hash), &mut loading.bytes).await
}

async fn environment_layer(
    folders: &ProjectFolders,
    working_directory: &Path,
    project_root: &Path,
) -> String {
    let branch = if folders.root() == project_root {
        "Branch: unavailable (branch discovery is not configured)".to_owned()
    } else {
        format!(
            "Checkout: your own Git worktree at {} on branch {}. The project folder {} is the shared checkout; leave it alone.",
            folders.root().display(),
            crate::seat_checkout::current_branch(folders.root())
                .await
                .unwrap_or_else(|| "(detached)".to_owned()),
            project_root.display()
        )
    };
    let mut text = format!(
        "Date: {}\nOS: {}\nCWD: {}\n{branch}",
        hull_core::Timestamp::now()
            .as_utc()
            .to_zoned(jiff::tz::TimeZone::system())
            .strftime("%Y-%m-%d"),
        std::env::consts::OS,
        working_directory.display()
    );
    text.push_str("\nFor an assigned file in this project, call project.read_file first with the path exactly as given. A filename alone is a path relative to the CWD; in messages and results, write a file outside the CWD as its absolute or ~/ path so links open it. Do not prefix the project name or check with list_projects, project.glob or project.list_dir first. Search when the path is ambiguous or the read reports it missing.");
    if folders.is_multiple() {
        text.push_str("\nProject folders (a relative path that starts with a folder name means that folder; write paths that way in messages so links open the right file):");
        for folder in folders.folders() {
            text.push_str(&format!("\n- {}: {}", folder.name, folder.root.display()));
        }
    }
    text
}

/// The project folder that contains a resolved working directory.
fn folder_root<'a>(folders: &'a ProjectFolders, working_directory: &Path) -> &'a Path {
    folders
        .containing(working_directory)
        .map_or_else(|| folders.root(), |folder| folder.root.as_path())
}

/// Resolves a saved working directory inside one of the project's folders.
pub(crate) async fn resolve_working_directory(
    folders: &ProjectFolders,
    relative: Option<&ProjectRelativePath>,
) -> Result<PathBuf, RuntimeError> {
    let root = folders.root();
    let candidate = relative.map_or_else(
        || root.to_path_buf(),
        |path| folders.resolve(root, Path::new(path.as_str())),
    );
    let working_directory = tokio::fs::canonicalize(candidate)
        .await
        .map_err(context_source_error)?;
    if folders.containing(&working_directory).is_none() || !working_directory.is_dir() {
        return Err(RuntimeError::ContextSourceUnavailable);
    }
    Ok(working_directory)
}

fn truncation_diagnostic(path: &Path) -> String {
    format!(
        "{} was truncated at the combined 1 MiB instruction limit.",
        path.display()
    )
}

fn context_source_error(error: std::io::Error) -> RuntimeError {
    RuntimeError::ContextSourceUnavailableCause(crate::ContextSourceCause::new(error))
}

#[cfg(test)]
mod tests;
