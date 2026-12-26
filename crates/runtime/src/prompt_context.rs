use crate::runtime_error::RuntimeStoreFailure;
use crate::{PromptId, Runtime, RuntimeError};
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
mod sources;
pub(super) use generation::prepare_generation_instructions;
use instruction_file::read_instruction_file;

/// Instructions from every file together, a memory bound rather than a model limit: a
/// repository's instruction files fit many times over.
pub const MAX_INSTRUCTION_BYTES: usize = 1024 * 1024;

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
    /// What a project's lead is told on top of its role.
    ProjectLead,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum TokenMeasurement {
    Unavailable { reason: String },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PromptContextLayer {
    pub kind: PromptLayerKind,
    /// The listed prompt this block holds, or is introduced by. `None` for a user's own file or
    /// a seat's role.
    pub prompt: Option<PromptId>,
    pub source: Option<PathBuf>,
    pub content: String,
    pub truncated: bool,
    pub token_measurement: TokenMeasurement,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PromptContextSnapshot {
    /// New-turn system prompt projection. Conversation history and tool-schema payloads are separate.
    pub layers: Vec<PromptContextLayer>,
    /// The tools offered with it. Hull reads their calls, so they are fixed.
    pub tools: Vec<hull_core::ToolSchema>,
    pub combined_prompt: String,
    pub diagnostics: Vec<String>,
    /// Display metadata only. The role is not promoted to a new system instruction.
    pub seat_role_metadata: String,
}

#[derive(Debug)]
pub(crate) struct LoadedPromptInstructions {
    pub layers: Vec<PromptContextLayer>,
    pub diagnostics: Vec<String>,
    /// Instructions the user asked for that were left out; shown in the chat.
    pub warnings: Vec<String>,
}

#[derive(Debug)]
struct LoadedText {
    path: PathBuf,
    text: String,
    truncated: bool,
}

impl Runtime {
    /// What `seat` receives on a fresh turn, without contacting a provider: its system blocks in
    /// order and its tools. `project` is `None` for Hull chat.
    ///
    /// # Errors
    /// Returns an error when the project or seat cannot be authorized, or a pinned instruction
    /// source is missing, unreadable, changed, or malformed.
    pub async fn prompt_context(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
    ) -> Result<PromptContextSnapshot, RuntimeError> {
        let seat_role_metadata = match project {
            Some(project) => {
                self.store_call(move |store| store.project_seat(project, seat))
                    .await
                    .map_err(|error| match error {
                        RuntimeError::Store(RuntimeStoreFailure(hull_store::StoreError::Team(
                            hull_store::TeamErrorKind::SeatNotFound,
                        ))) => RuntimeError::PromptContextSeatUnavailable,
                        error => error,
                    })?
                    .role
            }
            None => String::new(),
        };
        let base = if project.is_some() {
            PromptId::Seat
        } else {
            PromptId::HullChat
        };
        let instructions = self.instruction_layers(project, seat).await?;
        let mut layers = instructions.layers;
        layers.insert(
            0,
            layer(
                PromptLayerKind::Base,
                None,
                self.prompt_text(base).await?,
                false,
            )
            .listed(base),
        );
        for (kind, text) in
            crate::generation_admission::standing_instructions(self, project, seat).await?
        {
            let standing = layer(kind, None, text, false);
            layers.push(if kind == PromptLayerKind::ProjectLead {
                standing.listed(PromptId::ProjectLead)
            } else {
                standing
            });
        }
        layers.retain(|item| !item.content.is_empty());
        let combined_prompt = layers
            .iter()
            .map(|item| item.content.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        let mut diagnostics = instructions.diagnostics;
        diagnostics.extend(instructions.warnings);
        let tools = crate::generation_inner::tool_schemas(self, project).await?;
        Ok(PromptContextSnapshot {
            layers,
            tools,
            combined_prompt,
            diagnostics,
            seat_role_metadata,
        })
    }

    /// The system blocks between the base prompt and the seat's standing instructions.
    async fn instruction_layers(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
    ) -> Result<LoadedPromptInstructions, RuntimeError> {
        match project {
            Some(project) => self.project_instruction_layers(project, seat).await,
            None => {
                let data_dir = self.global_instructions_dir();
                let mut instructions =
                    load_prompt_instructions(None, None, data_dir.as_deref(), None).await?;
                let skills = self.skill_layer(None).await?;
                instructions.layers = ordered_layers(instructions.layers, skills, None);
                Ok(instructions)
            }
        }
    }

    async fn skill_layer(
        &self,
        project: Option<ProjectId>,
    ) -> Result<Option<PromptContextLayer>, RuntimeError> {
        let Some(index) = self
            .skill_model_index(project)
            .await
            .filter(|value| !value.is_empty())
        else {
            return Ok(None);
        };
        let introduction = self.prompt_text(PromptId::SkillIndex).await?;
        let index = index.replacen(PromptId::SkillIndex.shipped(), introduction.trim_end(), 1);
        Ok(Some(
            layer(PromptLayerKind::Skills, None, index, false).listed(PromptId::SkillIndex),
        ))
    }

    async fn project_instruction_layers(
        &self,
        project: ProjectId,
        seat: SeatId,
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
        let files = self.prompt_text(PromptId::Files).await?;
        let environment = environment_layer(&folders, &working_directory, &project_root, &files);
        instructions.layers = ordered_layers(
            instructions.layers,
            self.skill_layer(Some(project)).await?,
            Some(environment.await),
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

/// The seat's own file first, then skills, the user's and project's files, and the environment.
fn ordered_layers(
    instructions: Vec<PromptContextLayer>,
    skills: Option<PromptContextLayer>,
    environment: Option<String>,
) -> Vec<PromptContextLayer> {
    let (mut ordered, mut rest): (Vec<_>, Vec<_>) = instructions
        .into_iter()
        .partition(|item| item.kind == PromptLayerKind::Seat);
    ordered.extend(skills);
    ordered.append(&mut rest);
    if let Some(environment) = environment {
        ordered.push(
            layer(PromptLayerKind::Environment, None, environment, false).listed(PromptId::Files),
        );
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
                // The user's own file may import from anywhere, such as `~/.claude/CLAUDE.md`.
                let own = layers.len();
                push_with_imports(
                    PromptLayerKind::GlobalInstructions,
                    loaded,
                    None,
                    &mut loading,
                    &mut layers,
                    &mut diagnostics,
                )
                .await?;
                // Its imports are the user's own files.
                if let Some(item) = layers.get_mut(own) {
                    item.prompt = Some(PromptId::Instructions);
                }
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
        warnings: loading.warnings,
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
        // Claude Code keeps project instructions in either place.
        let claude = [
            directory.join("CLAUDE.md"),
            directory.join(".claude/CLAUDE.md"),
        ];
        let agents_exists = path_exists(&agents).await?;
        let mut files = Vec::new();
        for path in claude {
            if !path_exists(&path).await? {
                continue;
            }
            if agents_exists {
                diagnostics.push(format!(
                    "{} is ignored because {} is present and takes precedence.",
                    path.display(),
                    agents.display()
                ));
            } else {
                files.push(path);
            }
        }
        if agents_exists {
            files.push(agents.clone());
        }
        files.push(directory.join("CLAUDE.local.md"));
        let (rules_directory, rules_root) = (directory.clone(), root.to_path_buf());
        let rules =
            tokio::task::spawn_blocking(move || sources::rule_files(&rules_directory, &rules_root))
                .await
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        let first_rule = files.len();
        files.extend(rules);
        for (index, path) in files.into_iter().enumerate() {
            // A shared file linked in from outside the project is left out, not a failed run.
            let linked_outside = tokio::fs::canonicalize(&path)
                .await
                .is_ok_and(|canonical| !canonical.starts_with(root));
            if linked_outside && path != agents && path != directory.join("CLAUDE.md") {
                loading.warnings.push(format!(
                    "{} links outside the project, so it was not loaded.",
                    path.display()
                ));
                continue;
            }
            if let Some(mut loaded) = load_instruction_path(&path, root, loading).await? {
                if index >= first_rule {
                    loaded.text = sources::rule_text(&loaded.text);
                }
                push_with_imports(
                    PromptLayerKind::ProjectInstructions,
                    loaded,
                    Some(root),
                    loading,
                    layers,
                    diagnostics,
                )
                .await?;
            }
        }
    }
    Ok(())
}

/// Adds a loaded file, then the files it imports with `@path`. Imports from a project file stay
/// inside `boundary`, so a repository cannot pull the user's files into a prompt.
async fn push_with_imports(
    kind: PromptLayerKind,
    loaded: LoadedText,
    boundary: Option<&Path>,
    loading: &mut InstructionLoading,
    layers: &mut Vec<PromptContextLayer>,
    diagnostics: &mut Vec<String>,
) -> Result<(), RuntimeError> {
    let mut pending = Vec::new();
    let mut next = Some((loaded, 0));
    while let Some((loaded, depth)) = next.take() {
        if loaded.truncated {
            diagnostics.push(truncation_diagnostic(&loaded.path));
        }
        let base = loaded.path.parent().unwrap_or(Path::new("/"));
        let mut imports = sources::imports(&loaded.text, base);
        imports.reverse();
        pending.extend(
            imports
                .into_iter()
                .map(|path| (path, loaded.path.clone(), depth + 1)),
        );
        layers.push(layer(
            kind,
            Some(loaded.path),
            loaded.text,
            loaded.truncated,
        ));
        while let Some((path, from, depth)) = pending.pop() {
            // An `@word` that names no file is just text.
            let Ok(canonical) = tokio::fs::canonicalize(&path).await else {
                continue;
            };
            if !canonical.is_file() {
                continue;
            }
            let left_out =
                |reason: &str| format!("{} imports {}, {reason}", from.display(), path.display());
            if boundary.is_some_and(|root| !canonical.starts_with(root)) {
                loading.warnings.push(left_out(
                    "which is outside the project, so it was not loaded. Import it from Hull instructions in Settings instead.",
                ));
            } else if depth > sources::MAX_IMPORT_DEPTH {
                loading.warnings.push(left_out(
                    "more than four imports deep, so it was not loaded.",
                ));
            } else if loading.first_load(&canonical).await? {
                match read_instruction_file(canonical, None, &mut loading.bytes).await {
                    Ok(loaded) => {
                        next = Some((loaded, depth));
                        break;
                    }
                    Err(_) => loading
                        .warnings
                        .push(left_out("which could not be read as text.")),
                }
            }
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

/// Names the instruction source files to shorten once the provider reports its system
/// instructions are over its limit. Hull's own prompt and saved role are not blamed; with no
/// source file there is nothing to name, so the provider's own error stands.
pub(super) fn system_instruction_limit_error(
    layers: &[PromptContextLayer],
) -> Option<RuntimeError> {
    let files = layers
        .iter()
        .filter_map(|layer| layer.source.as_ref())
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>();
    (!files.is_empty()).then(|| RuntimeError::SystemInstructionsExceedLimit {
        files: files.join(", "),
    })
}

/// Only measured after a failed turn. History, tool definitions and the skill index must not be
/// blamed on the user's instruction files.
pub(super) fn instruction_budget_error(
    layers: Vec<PromptContextLayer>,
    parts: &crate::context_compaction::RequestParts,
    budget: u32,
) -> Option<RuntimeError> {
    let mut files = Vec::new();
    let messages = system_messages(layers.into_iter().filter(|layer| {
        if let Some(path) = &layer.source
            && !layer.content.is_empty()
        {
            files.push(path.display().to_string());
            true
        } else {
            false
        }
    }));
    let tokens = parts.message_tokens(&messages);
    (tokens > budget).then(|| RuntimeError::InstructionsExceedBudget {
        files: files.join(", "),
        budget,
        tokens,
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
        prompt: None,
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

impl PromptContextLayer {
    fn listed(mut self, prompt: PromptId) -> Self {
        self.prompt = Some(prompt);
        self
    }
}

async fn path_exists(path: &Path) -> Result<bool, RuntimeError> {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    match tokio::fs::metadata(path).await {
        Ok(_) => Ok(true),
        Err(error) if matches!(error.kind(), NotFound | NotADirectory) => Ok(false),
        Err(error) => Err(context_source_error(error)),
    }
}

/// What the instruction files loaded so far hold: their bytes, and each file's identity, so a file
/// reached by two paths (a symlink, or one folder inside another) loads once.
#[derive(Default)]
struct InstructionLoading {
    bytes: usize,
    files: HashSet<(u64, u64)>,
    warnings: Vec<String>,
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
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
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
    files: &str,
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
            .to_zoned_datetime(jiff::tz::TimeZone::system())
            .strftime("%Y-%m-%d"),
        std::env::consts::OS,
        working_directory.display()
    );
    text.push('\n');
    text.push_str(files.trim_end());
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
