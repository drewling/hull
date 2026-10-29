use crate::{Runtime, RuntimeError};
use hull_core::{
    ContentBlock, ContentHash, Message, MessageId, ProjectId, Role, SeatId, SourceRevision,
};
use hull_store::{PortableDefinitionEntity, ProjectRecord};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use tokio::io::AsyncReadExt;

pub const MAX_INSTRUCTION_BYTES: usize = 32 * 1024;
const READ_CHUNK_BYTES: usize = 8192;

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
        let root = canonical_project_root(&roster.project).await?;
        let seat_source = self.seat_instruction_source(project, seat).await?;
        let paths = self.hook_paths_for_project(project);
        let data_dir = paths.as_ref().map(|paths| paths.user_data_dir.as_path());
        let instructions =
            load_prompt_instructions(Some(&root), data_dir, seat_source.as_ref()).await?;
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
            Some(environment_layer(Some(&root))),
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
        diagnostics.push(
            "The registered project root is the only configured working directory; nested cwd-specific instruction files are not loaded.".into(),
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
    ) -> Result<Vec<Message>, RuntimeError> {
        let roster = self.project_roster(project, 1).await?;
        let project_root = match roster.project.root.as_ref() {
            Some(_) => Some(canonical_project_root(&roster.project).await?),
            None => None,
        };
        let seat_source = self.seat_instruction_source(project, seat).await?;
        let paths = self.hook_paths_for_project(project);
        let data_dir = paths.as_ref().map(|paths| paths.user_data_dir.as_path());
        let instructions =
            load_prompt_instructions(project_root.as_deref(), data_dir, seat_source.as_ref())
                .await?;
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
            Some(environment_layer(project_root.as_deref())),
        );
        Ok(system_messages(
            &layers
                .into_iter()
                .filter(|item| item.kind != PromptLayerKind::Base)
                .collect::<Vec<_>>(),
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

    if let Some(root) = root.as_deref() {
        append_project_instruction_layer(root, &mut byte_budget, &mut layers, &mut diagnostics)
            .await?;
    }
    Ok(LoadedPromptInstructions {
        layers,
        diagnostics,
    })
}

async fn append_project_instruction_layer(
    root: &Path,
    byte_budget: &mut usize,
    layers: &mut Vec<PromptContextLayer>,
    diagnostics: &mut Vec<String>,
) -> Result<(), RuntimeError> {
    let agents = root.join("AGENTS.md");
    let claude = root.join("CLAUDE.md");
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

async fn canonical_project_root(project: &ProjectRecord) -> Result<PathBuf, RuntimeError> {
    let root = project
        .root
        .as_ref()
        .ok_or(RuntimeError::ContextSourceUnavailable)?;
    let root = tokio::fs::canonicalize(root)
        .await
        .map_err(context_source_error)?;
    if !root.is_dir() {
        return Err(RuntimeError::ContextSourceUnavailable);
    }
    Ok(root)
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

async fn read_instruction_file(
    canonical: PathBuf,
    expected_hash: Option<&ContentHash>,
    budget: &mut usize,
) -> Result<LoadedText, RuntimeError> {
    let remaining = MAX_INSTRUCTION_BYTES.saturating_sub(*budget);
    let mut file = tokio::fs::File::open(&canonical)
        .await
        .map_err(context_source_error)?;
    let mut visible = Vec::with_capacity(remaining.min(READ_CHUNK_BYTES));
    let mut buffer = vec![0u8; READ_CHUNK_BYTES];
    let mut hasher = Sha256::new();
    let mut truncated = false;
    loop {
        let read = file.read(&mut buffer).await.map_err(context_source_error)?;
        if read == 0 {
            break;
        }
        if expected_hash.is_some() {
            hasher.update(&buffer[..read]);
        }
        let available = remaining.saturating_sub(visible.len());
        let copied = read.min(available);
        visible.extend_from_slice(&buffer[..copied]);
        if copied < read {
            truncated = true;
            if expected_hash.is_none() {
                break;
            }
        }
        if remaining == 0 {
            truncated = true;
            if expected_hash.is_none() {
                break;
            }
        }
    }
    if let Some(expected) = expected_hash {
        let mut digest = String::with_capacity(64);
        for byte in hasher.finalize() {
            digest.push(char::from(b"0123456789abcdef"[(byte >> 4) as usize]));
            digest.push(char::from(b"0123456789abcdef"[(byte & 0x0f) as usize]));
        }
        let actual =
            ContentHash::new(digest).map_err(|_| RuntimeError::ContextSourceUnavailable)?;
        if &actual != expected {
            return Err(RuntimeError::ContextSourceUnavailable);
        }
    }
    let text = match String::from_utf8(visible) {
        Ok(text) => text,
        Err(error) if truncated && error.utf8_error().error_len().is_none() => {
            let valid = error.utf8_error().valid_up_to();
            String::from_utf8(error.into_bytes()[..valid].to_vec())
                .map_err(|_| RuntimeError::ContextSourceUnavailable)?
        }
        Err(_) => return Err(RuntimeError::ContextSourceUnavailable),
    };
    *budget = budget.saturating_add(text.len());
    Ok(LoadedText {
        path: canonical,
        text,
        truncated,
    })
}

fn environment_layer(project_root: Option<&Path>) -> String {
    let cwd = project_root.map_or_else(
        || "unavailable (project has no registered root)".to_owned(),
        |root| root.display().to_string(),
    );
    format!(
        "Date: {}\nOS: {}\nCWD: {}\nBranch: unavailable (branch discovery is not configured)",
        chrono::Local::now().format("%Y-%m-%d"),
        std::env::consts::OS,
        cwd
    )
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

        tokio::fs::write(&path, b"changed bytes").await.unwrap();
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
        let loaded = load_prompt_instructions(Some(root.path()), Some(data.path()), None)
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
}
