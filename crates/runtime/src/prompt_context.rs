use crate::{Runtime, RuntimeError};
use hull_core::{
    ContentBlock, ContentHash, Message, MessageId, ProjectId, ProjectRelativePath, Role, SeatId,
    SourceRevision,
};
use hull_store::{PortableDefinitionEntity, ProjectRecord};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

mod generation;
mod instruction_file;
pub(super) use generation::{is_instruction_warning, prepare_generation_instructions};
use instruction_file::read_instruction_file;

pub const MAX_INSTRUCTION_BYTES: usize = 32 * 1024;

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
        let _operation = self.begin_public_operation()?;
        let roster = self.project_roster(project, 1).await?;
        let seat_record = self
            .store_call(move |store| store.project_seat(project, seat))
            .await
            .map_err(|error| match error {
                RuntimeError::Store(hull_store::StoreError::SeatNotFound) => {
                    RuntimeError::PromptContextSeatUnavailable
                }
                error => error,
            })?;
        let root = optional_project_root(&roster.project).await?;
        let working_directory = self
            .seat_working_directory(project, seat, root.as_deref())
            .await?;
        let seat_source = self.seat_instruction_source(project, seat).await?;
        let paths = self.hook_paths_for_project(project);
        let data_dir = paths.as_ref().map(|paths| paths.user_data_dir.as_path());
        let instructions = load_prompt_instructions(
            root.as_deref(),
            working_directory.path.as_deref(),
            data_dir,
            seat_source.as_ref(),
        )
        .await?;
        let base = options
            .system_prompt
            .unwrap_or_else(|| super::DEFAULT_SEAT_SYSTEM_PROMPT.to_owned());
        let base = match options.append_system_prompt {
            Some(append) if !append.is_empty() => format!("{base}\n\n{append}"),
            _ => base,
        };
        let skill_index = self
            .skill_model_index(project)
            .await
            .filter(|value| !value.is_empty());
        let layers = ordered_layers(
            layer(PromptLayerKind::Base, None, base, false),
            instructions.layers,
            skill_index,
            Some(environment_layer(
                working_directory.path.as_deref(),
                working_directory.revision,
            )),
        );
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

    pub(super) async fn prompt_instruction_messages(
        &self,
        project: ProjectId,
        seat: SeatId,
        include_skills: bool,
    ) -> Result<(Vec<Message>, Vec<String>), RuntimeError> {
        let roster = self.project_roster(project, 1).await?;
        let project_root = optional_project_root(&roster.project).await?;
        let working_directory = self
            .seat_working_directory(project, seat, project_root.as_deref())
            .await?;
        let seat_source = self.seat_instruction_source(project, seat).await?;
        let paths = self.hook_paths_for_project(project);
        let data_dir = paths.as_ref().map(|paths| paths.user_data_dir.as_path());
        let instructions = load_prompt_instructions(
            project_root.as_deref(),
            working_directory.path.as_deref(),
            data_dir,
            seat_source.as_ref(),
        )
        .await?;
        let warnings = instructions
            .layers
            .iter()
            .filter(|layer| layer.truncated)
            .map(generation::truncation_warning)
            .collect::<Vec<_>>();
        let skill_index = if include_skills {
            self.skill_model_index(project)
                .await
                .filter(|value| !value.is_empty())
        } else {
            None
        };
        let layers = ordered_layers(
            layer(PromptLayerKind::Base, None, String::new(), false),
            instructions.layers,
            skill_index,
            Some(environment_layer(
                working_directory.path.as_deref(),
                working_directory.revision,
            )),
        );
        Ok((
            system_messages(
                &layers
                    .into_iter()
                    .filter(|item| item.kind != PromptLayerKind::Base)
                    .collect::<Vec<_>>(),
            ),
            warnings,
        ))
    }

    async fn seat_instruction_source(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<Option<SourceRevision>, RuntimeError> {
        let sources = self
            .store_call(move |store| store.portable_project_definition_sources(project))
            .await?;
        Ok(sources.and_then(|sources| {
            sources.references.into_iter().find_map(|reference| {
                (reference.entity == PortableDefinitionEntity::Seat(seat))
                    .then_some(reference.source)
            })
        }))
    }

    async fn seat_working_directory(
        &self,
        project: ProjectId,
        seat: SeatId,
        project_root: Option<&Path>,
    ) -> Result<ResolvedWorkingDirectory, RuntimeError> {
        let preference = self
            .store_call(move |store| store.seat_working_directory(project, seat))
            .await?;
        Ok(ResolvedWorkingDirectory {
            path: resolve_working_directory(project_root, preference.path.as_ref()).await?,
            revision: preference.revision,
        })
    }

    pub(crate) async fn resolved_seat_working_directory(
        &self,
        project: ProjectId,
        seat: SeatId,
        project_root: Option<&Path>,
    ) -> Result<Option<PathBuf>, RuntimeError> {
        Ok(self
            .seat_working_directory(project, seat, project_root)
            .await?
            .path)
    }
}

struct ResolvedWorkingDirectory {
    path: Option<PathBuf>,
    revision: u64,
}

fn ordered_layers(
    base: PromptContextLayer,
    mut instructions: Vec<PromptContextLayer>,
    skill_index: Option<String>,
    environment: Option<String>,
) -> Vec<PromptContextLayer> {
    let mut ordered = vec![base];
    if let Some(position) = instructions
        .iter()
        .position(|item| item.kind == PromptLayerKind::Seat)
    {
        ordered.push(instructions.remove(position));
    }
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

pub(crate) async fn load_prompt_instructions(
    project_root: Option<&Path>,
    working_directory: Option<&Path>,
    user_data_dir: Option<&Path>,
    seat_source: Option<&SourceRevision>,
) -> Result<LoadedPromptInstructions, RuntimeError> {
    let root = match project_root {
        Some(root) => {
            let root = tokio::fs::canonicalize(root)
                .await
                .map_err(context_source_error)?;
            if !root.is_dir() {
                return Err(RuntimeError::ContextSourceUnavailable);
            }
            Some(root)
        }
        None if seat_source.is_some() => return Err(RuntimeError::ContextSourceUnavailable),
        None => None,
    };
    let mut layers = Vec::new();
    let mut diagnostics = Vec::new();
    let mut byte_budget = 0usize;

    if let Some(source) = seat_source {
        let loaded = load_project_instruction_source(
            root.as_deref()
                .ok_or(RuntimeError::ContextSourceUnavailable)?,
            &source.path,
            &source.content_hash,
            &mut byte_budget,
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
    } else {
        diagnostics
            .push("No custom seat prompt is registered; stored role remains metadata only.".into());
    }

    if let Some(data_dir) = user_data_dir {
        let path = data_dir.join("AGENTS.md");
        if let Some(loaded) = load_instruction_path(&path, data_dir, &mut byte_budget).await? {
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
    } else {
        diagnostics.push(
            "Global Hull instructions unavailable: Runtime has no effective host data directory."
                .into(),
        );
    }

    if let (Some(root), Some(working_directory)) = (root.as_deref(), working_directory) {
        append_project_instruction_layers(
            root,
            working_directory,
            &mut byte_budget,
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
    byte_budget: &mut usize,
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
            && let Some(loaded) = load_instruction_path(&path, root, byte_budget).await?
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

pub(crate) fn system_messages(layers: &[PromptContextLayer]) -> Vec<Message> {
    layers
        .iter()
        .filter(|item| !item.content.is_empty())
        .map(|item| {
            Message::new(
                MessageId::new(),
                Role::System,
                vec![ContentBlock::Text {
                    text: item.content.clone(),
                }],
            )
        })
        .collect()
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

async fn optional_project_root(project: &ProjectRecord) -> Result<Option<PathBuf>, RuntimeError> {
    let Some(root) = project.root.as_ref() else {
        return Ok(None);
    };
    let root = tokio::fs::canonicalize(root)
        .await
        .map_err(context_source_error)?;
    if !root.is_dir() {
        return Err(RuntimeError::ContextSourceUnavailable);
    }
    Ok(Some(root))
}

async fn path_exists(path: &Path) -> Result<bool, RuntimeError> {
    match tokio::fs::metadata(path).await {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(context_source_error(error)),
    }
}

async fn load_instruction_path(
    path: &Path,
    boundary: &Path,
    budget: &mut usize,
) -> Result<Option<LoadedText>, RuntimeError> {
    let canonical = match tokio::fs::canonicalize(path).await {
        Ok(path) => path,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(context_source_error(error)),
    };
    let canonical_boundary = tokio::fs::canonicalize(boundary)
        .await
        .map_err(context_source_error)?;
    if !canonical.starts_with(&canonical_boundary) {
        return Err(RuntimeError::ContextSourceUnavailable);
    }
    read_instruction_file(canonical, None, budget)
        .await
        .map(Some)
}

async fn load_project_instruction_source(
    root: &Path,
    relative: &hull_core::ProjectRelativePath,
    expected_hash: &ContentHash,
    budget: &mut usize,
) -> Result<LoadedText, RuntimeError> {
    let boundary = tokio::fs::canonicalize(root)
        .await
        .map_err(context_source_error)?;
    let candidate = boundary.join(relative.as_str());
    let canonical = tokio::fs::canonicalize(candidate)
        .await
        .map_err(context_source_error)?;
    if !canonical.starts_with(&boundary) {
        return Err(RuntimeError::ContextSourceUnavailable);
    }
    read_instruction_file(canonical, Some(expected_hash), budget).await
}

fn environment_layer(working_directory: Option<&Path>, revision: u64) -> String {
    let cwd = working_directory.map_or_else(
        || "unavailable (project has no registered root)".to_owned(),
        |working_directory| working_directory.display().to_string(),
    );
    format!(
        "Date: {}\nOS: {}\nCWD: {}\nCWD revision: {}\nBranch: unavailable (branch discovery is not configured)",
        chrono::Local::now().format("%Y-%m-%d"),
        std::env::consts::OS,
        cwd,
        revision
    )
}

async fn resolve_working_directory(
    project_root: Option<&Path>,
    relative: Option<&ProjectRelativePath>,
) -> Result<Option<PathBuf>, RuntimeError> {
    let Some(root) = project_root else {
        return if relative.is_some() {
            Err(RuntimeError::ContextSourceUnavailable)
        } else {
            Ok(None)
        };
    };
    let candidate = relative.map_or_else(|| root.to_path_buf(), |path| root.join(path.as_str()));
    let working_directory = tokio::fs::canonicalize(candidate)
        .await
        .map_err(context_source_error)?;
    if !working_directory.starts_with(root) || !working_directory.is_dir() {
        return Err(RuntimeError::ContextSourceUnavailable);
    }
    Ok(Some(working_directory))
}

fn truncation_diagnostic(path: &Path) -> String {
    format!(
        "{} was truncated at the combined {MAX_INSTRUCTION_BYTES}-byte instruction limit.",
        path.display()
    )
}

fn context_source_error(error: std::io::Error) -> RuntimeError {
    RuntimeError::ContextSourceUnavailableCause(crate::ContextSourceCause::new(error))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn environment_context_exposes_working_directory_revision_for_cas() {
        let environment = environment_layer(Some(Path::new("/project/apps/api")), 7);

        assert!(environment.contains("CWD: /project/apps/api"));
        assert!(environment.contains("CWD revision: 7"));
    }

    #[test]
    fn prompt_layers_keep_stable_order_and_mark_local_counts_unavailable() {
        let seat = layer(PromptLayerKind::Seat, None, "seat".into(), false);
        let global = layer(
            PromptLayerKind::GlobalInstructions,
            None,
            "global".into(),
            false,
        );
        let project = layer(
            PromptLayerKind::ProjectInstructions,
            None,
            "project".into(),
            false,
        );
        let layers = ordered_layers(
            layer(PromptLayerKind::Base, None, "base".into(), false),
            vec![global, project, seat],
            Some("skills".into()),
            Some("environment".into()),
        );
        assert_eq!(
            layers.iter().map(|item| item.kind).collect::<Vec<_>>(),
            [
                PromptLayerKind::Base,
                PromptLayerKind::Seat,
                PromptLayerKind::Skills,
                PromptLayerKind::GlobalInstructions,
                PromptLayerKind::ProjectInstructions,
                PromptLayerKind::Environment,
            ]
        );
        assert!(matches!(
            layers[0].token_measurement,
            TokenMeasurement::Unavailable { .. }
        ));
    }

    #[tokio::test]
    async fn instruction_files_obey_combined_byte_budget_and_pinned_hash() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("seat.md");
        let content = format!("{}end", "x".repeat(MAX_INSTRUCTION_BYTES));
        tokio::fs::write(&path, content.as_bytes()).await.unwrap();
        let mut budget = 0;
        let loaded = read_instruction_file(path.clone(), None, &mut budget)
            .await
            .unwrap();
        assert!(loaded.truncated);
        assert_eq!(loaded.text.len(), MAX_INSTRUCTION_BYTES);
        assert_eq!(budget, MAX_INSTRUCTION_BYTES);

        let seat_path = hull_core::ProjectRelativePath::new("seat.md").unwrap();
        let expected = ContentHash::sha256(content.as_bytes());
        let mut pinned_budget = 0;
        let loaded =
            load_project_instruction_source(root.path(), &seat_path, &expected, &mut pinned_budget)
                .await
                .unwrap();
        assert!(loaded.truncated);
        assert_eq!(loaded.text.len(), MAX_INSTRUCTION_BYTES);

        let changed_tail = format!("{}new", "x".repeat(MAX_INSTRUCTION_BYTES));
        tokio::fs::write(&path, changed_tail.as_bytes())
            .await
            .unwrap();
        let mut stale_budget = 0;
        assert!(matches!(
            load_project_instruction_source(root.path(), &seat_path, &expected, &mut stale_budget)
                .await,
            Err(RuntimeError::ContextSourceUnavailable)
        ));
    }

    #[tokio::test]
    async fn instruction_truncation_preserves_utf8_without_hiding_malformed_bytes() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("AGENTS.md");
        let content = format!("{}é", "x".repeat(MAX_INSTRUCTION_BYTES - 1));
        tokio::fs::write(&path, content.as_bytes()).await.unwrap();
        let loaded = read_instruction_file(path.clone(), None, &mut 0)
            .await
            .unwrap();
        assert!(loaded.truncated);
        assert_eq!(loaded.text.len(), MAX_INSTRUCTION_BYTES - 1);

        let mut invalid = vec![b'x'; MAX_INSTRUCTION_BYTES + 1];
        invalid[1] = 0xff;
        tokio::fs::write(&path, invalid).await.unwrap();
        assert!(matches!(
            read_instruction_file(path, None, &mut 0).await,
            Err(RuntimeError::ContextSourceUnavailable)
        ));
    }

    #[tokio::test]
    async fn global_hull_instructions_precede_project_fallback_with_conflict_notice() {
        let root = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        tokio::fs::write(root.path().join("AGENTS.md"), "project primary")
            .await
            .unwrap();
        tokio::fs::write(root.path().join("CLAUDE.md"), "ignored compatibility file")
            .await
            .unwrap();
        tokio::fs::write(data.path().join("AGENTS.md"), "global hull instructions")
            .await
            .unwrap();
        let canonical_root = tokio::fs::canonicalize(root.path()).await.unwrap();
        let loaded = load_prompt_instructions(
            Some(&canonical_root),
            Some(&canonical_root),
            Some(data.path()),
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            loaded
                .layers
                .iter()
                .map(|item| item.kind)
                .collect::<Vec<_>>(),
            [
                PromptLayerKind::GlobalInstructions,
                PromptLayerKind::ProjectInstructions,
            ]
        );
        assert_eq!(loaded.layers[0].content, "global hull instructions");
        assert_eq!(loaded.layers[1].content, "project primary");
        assert!(
            loaded
                .diagnostics
                .iter()
                .any(|message| message.contains("CLAUDE.md is ignored"))
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pinned_seat_instruction_cannot_escape_project_root_through_symlink() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let path = root.path().join("seat.md");
        tokio::fs::write(outside.path().join("private.md"), "outside")
            .await
            .unwrap();
        tokio::fs::symlink(outside.path().join("private.md"), &path)
            .await
            .unwrap();
        let relative = hull_core::ProjectRelativePath::new("seat.md").unwrap();
        let expected = ContentHash::sha256(b"outside");
        let mut budget = 0;
        assert!(matches!(
            load_project_instruction_source(root.path(), &relative, &expected, &mut budget).await,
            Err(RuntimeError::ContextSourceUnavailable)
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn working_directory_resolution_rejects_invalid_saved_paths() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let missing = ProjectRelativePath::new("missing-directory").unwrap();
        assert!(matches!(
            resolve_working_directory(Some(root.path()), Some(&missing)).await,
            Err(RuntimeError::ContextSourceUnavailableCause(_))
                | Err(RuntimeError::ContextSourceUnavailable)
        ));

        let linked = root.path().join("linked");
        tokio::fs::symlink(outside.path(), &linked).await.unwrap();
        let relative = ProjectRelativePath::new("linked").unwrap();

        assert!(matches!(
            resolve_working_directory(Some(root.path()), Some(&relative)).await,
            Err(RuntimeError::ContextSourceUnavailable)
        ));
    }
}
