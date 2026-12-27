//! Project-scoped skill discovery with metadata-only indexes and explicit body loading.
//!
//! Discovery reads only YAML frontmatter. A skill body or supporting resource is read only after
//! the selected skill is explicitly loaded. Call [`SkillRegistry::discover`] again to refresh the
//! filesystem snapshot; the registry does not retain file contents.

pub mod discovery;
mod index;
pub(crate) mod management;
mod metadata;

pub(crate) use metadata::split_frontmatter;

use crate::PromptId;
use hull_core::ContentHash;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};
use thiserror::Error;

const MAX_DISCOVERED_DIRECTORIES: usize = 512;
const RESERVED_STAGING_DIRECTORY_PREFIX: &str = ".hull-skill-install-";
const MAX_SKILL_LIST_ENTRIES: usize = 50;
const MAX_MODEL_SKILL_INDEX_BYTES: usize = 8 * 1024;
const BUILTIN_SKILLS: &[(&str, &str, PromptId)] = &[
    (
        "hull-app",
        "Using Hull features, project secrets, settings, seats, Inbox, Away and routines. Which actions to delegate or leave to the user. Load when asked how Hull works.",
        PromptId::AppGuide,
    ),
    (
        "hull-internals",
        "How Hull works inside: message delivery and queuing, runs and Interrupted, shared state and history, working folders and paths, Away triage, completion, tools. Load when asked why Hull behaved a certain way, or before relying on one of these mechanics.",
        PromptId::InternalsGuide,
    ),
    (
        "hull-team",
        "Hull's rules for delegating project work to leads and seats. Load only when staffing or delegating project work.",
        PromptId::TeamGuide,
    ),
    (
        "hull-questions",
        "Hull's rules for project.ask_user, Away decisions and interrupted runs. Load only when using one of them.",
        PromptId::QuestionsGuide,
    ),
];

/// A built-in guide as the model reads it: the saved edit in `edits`, else the shipped text.
pub(crate) fn builtin_skill_body(
    key: &str,
    edits: Option<&Path>,
) -> Result<String, SkillLoadError> {
    let (_, _, guide) = BUILTIN_SKILLS
        .iter()
        .find(|(name, _, _)| *name == key)
        .ok_or(SkillLoadError::Changed)?;
    crate::prompts::text_in(edits, *guide)
        .map_err(|error| SkillLoadError::Read(std::io::Error::other(error)))
}

pub(crate) fn parse_skill_body(
    content: &str,
    expected_name: &str,
) -> Result<String, SkillLoadError> {
    metadata::parse_skill_body(content, expected_name).map(str::to_owned)
}

#[derive(
    Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, serde::Deserialize, serde::Serialize,
)]
pub struct SkillSourceId(pub String);

#[derive(Clone, Debug, Eq, Hash, PartialEq, serde::Deserialize, serde::Serialize)]
pub enum SkillDefinitionIdentity {
    File {
        source_id: SkillSourceId,
        canonical_path: PathBuf,
    },
    BuiltIn {
        key: String,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SkillScope {
    BuiltIn,
    Project,
    User,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SkillMetadata {
    pub name: String,
    pub description: String,
    pub source: PathBuf,
    pub scope: SkillScope,
    pub source_id: SkillSourceId,
    pub definition_hash: Option<ContentHash>,
    /// `true` skills remain explicitly loadable but are excluded from model invocation indexes.
    pub disable_model_invocation: bool,
    /// Lower-priority definitions with the same name, retained for visible collision diagnostics.
    pub shadowed_sources: Vec<PathBuf>,
    /// The skill folder is a link; `source` is the file it leads to, which Hull does not delete.
    pub linked: bool,
}

impl SkillMetadata {
    pub(crate) fn identity(&self) -> SkillDefinitionIdentity {
        if self.scope == SkillScope::BuiltIn {
            SkillDefinitionIdentity::BuiltIn {
                key: self.name.clone(),
            }
        } else {
            SkillDefinitionIdentity::File {
                source_id: self.source_id.clone(),
                canonical_path: self.source.clone(),
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SkillDiagnosticKind {
    Definition,
    IncompleteDiscovery,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SkillDiagnostic {
    pub source: PathBuf,
    pub message: String,
    pub kind: SkillDiagnosticKind,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SkillListEntry {
    pub name: String,
    pub description: String,
    pub scope: SkillScope,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SkillListPage {
    pub entries: Vec<SkillListEntry>,
    /// Visible skills after this page; list again from `offset + entries.len()` to read them.
    pub omitted: usize,
    pub discovery_incomplete: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SkillRegistry {
    /// The Hull data directory holding edited built-in guides.
    guide_edits: Option<PathBuf>,
    entries: Vec<SkillMetadata>,
    definitions: Vec<SkillMetadata>,
    diagnostics: Vec<SkillDiagnostic>,
    invalid_definition_names: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LoadedSkill {
    pub metadata: SkillMetadata,
    pub body: String,
}

impl LoadedSkill {
    /// The body with `arguments` and Claude Code's folder variables filled in.
    /// Built-in guides are not templates: their `$0` and `$NAME` are shell.
    pub(crate) fn expanded(&self, arguments: &str, project_root: Option<&Path>) -> String {
        if self.metadata.scope == SkillScope::BuiltIn {
            return self.body.clone();
        }
        let mut body = crate::commands::expand_arguments(&self.body, arguments);
        if let Some(folder) = self.metadata.source.parent() {
            body = body.replace("${CLAUDE_SKILL_DIR}", &folder.to_string_lossy());
        }
        if let Some(root) = project_root {
            body = body.replace("${CLAUDE_PROJECT_DIR}", &root.to_string_lossy());
        }
        body
    }
}

#[derive(Debug, Error)]
pub enum SkillLoadError {
    #[error("skill is not available")]
    NotFound,
    #[error("skill is disabled for model invocation")]
    Disabled,
    #[error("skill definition is invalid")]
    InvalidDefinition,
    #[error("skill content is invalid or no longer matches its index")]
    Changed,
    #[error("skill content could not be read")]
    Read(#[source] std::io::Error),
}

/// The project folder, then each repository directly inside it in name order. Their skill and
/// command folders all belong to the project, and an earlier folder wins a name.
pub(crate) fn project_folders(root: &Path) -> Vec<PathBuf> {
    let mut folders: Vec<_> = fs::read_dir(root)
        .inspect_err(|error| tracing::warn!(%error, ?root, "project folder could not be listed"))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        // A linked folder could lead out of the project.
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path())
        .filter(|path| path.join(".git").exists())
        .collect();
    folders.sort();
    folders.insert(0, root.to_path_buf());
    folders
}

struct Candidate {
    metadata: SkillMetadata,
    priority: usize,
}

struct DiscoverySource<'a> {
    id: &'a SkillSourceId,
    scope: SkillScope,
    priority: usize,
    /// The project a skill link must stay inside.
    confine: Option<&'a Path>,
}

enum SkillDirectoryScanEntry {
    ReservedStaging,
    Directory(PathBuf),
    DanglingLink(PathBuf),
    Other,
    Unreadable {
        path: PathBuf,
        error: std::io::Error,
        context: &'static str,
    },
}

#[derive(Default)]
struct DiscoveryState {
    candidates: Vec<Candidate>,
    diagnostics: Vec<SkillDiagnostic>,
    invalid_definition_names: Vec<String>,
}

impl SkillRegistry {
    /// Discovers skills in deterministic precedence order: project `.agents`, project `.claude`,
    /// the same in each of its repositories, user `.agents`, then user `.claude`. A missing root or
    /// skills directory is valid.
    #[must_use]
    pub fn discover(project_root: Option<&Path>, user_root: Option<&Path>) -> Self {
        Self::discover_with_directory_limit(project_root, user_root, MAX_DISCOVERED_DIRECTORIES)
    }

    fn discover_with_directory_limit(
        project_root: Option<&Path>,
        user_root: Option<&Path>,
        directory_limit: usize,
    ) -> Self {
        let discovery = DiscoveryState::fixed_roots(project_root, user_root, directory_limit);
        Self::from_candidates(
            discovery.candidates,
            &[],
            discovery.diagnostics,
            discovery.invalid_definition_names,
        )
    }

    #[must_use]
    pub(crate) fn with_guide_edits(mut self, dir: Option<PathBuf>) -> Self {
        self.guide_edits = dir;
        self
    }

    #[must_use]
    pub fn entries(&self) -> &[SkillMetadata] {
        &self.entries
    }

    #[must_use]
    pub fn diagnostics(&self) -> &[SkillDiagnostic] {
        &self.diagnostics
    }

    #[must_use]
    pub(crate) fn definitions(&self) -> &[SkillMetadata] {
        &self.definitions
    }

    fn from_candidates(
        candidates: Vec<Candidate>,
        disabled: &[SkillDefinitionIdentity],
        diagnostics: Vec<SkillDiagnostic>,
        invalid_definition_names: Vec<String>,
    ) -> Self {
        let definitions = candidates
            .iter()
            .map(|candidate| candidate.metadata.clone())
            .collect();
        let mut candidates: Vec<_> = candidates
            .into_iter()
            .filter(|candidate| !disabled.contains(&candidate.metadata.identity()))
            .collect();
        candidates.sort_by(|left, right| {
            left.priority
                .cmp(&right.priority)
                .then_with(|| left.metadata.name.cmp(&right.metadata.name))
                .then_with(|| left.metadata.source.cmp(&right.metadata.source))
        });
        let mut chosen = BTreeMap::<String, SkillMetadata>::new();
        for candidate in candidates {
            let name = candidate.metadata.name.clone();
            if let Some(existing) = chosen.get_mut(&name) {
                // The same skill installed in two places is normal, not an error.
                existing.shadowed_sources.push(candidate.metadata.source);
            } else {
                chosen.insert(name, candidate.metadata);
            }
        }
        Self {
            guide_edits: None,
            entries: chosen.into_values().collect(),
            definitions,
            diagnostics,
            invalid_definition_names,
        }
    }

    /// Loads the chosen skill body from disk. Re-discover first when the filesystem may have
    /// changed so newly added or shadowing definitions take effect on the next invocation.
    ///
    /// # Errors
    /// Returns [`SkillLoadError`] when the skill is absent, unreadable, or no longer matches its
    /// discovered metadata.
    pub fn load(&self, name: &str) -> Result<LoadedSkill, SkillLoadError> {
        let metadata = self
            .entries
            .iter()
            .find(|entry| entry.name == name)
            .cloned()
            .ok_or(SkillLoadError::NotFound)?;
        if metadata.scope == SkillScope::BuiltIn {
            let body = builtin_skill_body(&metadata.name, self.guide_edits.as_deref())?;
            return Ok(LoadedSkill { metadata, body });
        }
        let skills_root = metadata
            .source
            .parent()
            .and_then(Path::parent)
            .ok_or(SkillLoadError::Changed)?;
        let body = metadata::read_skill_body(&metadata.source, skills_root, name)?;
        Ok(LoadedSkill { metadata, body })
    }

    /// Loads a skill only when it permits model invocation.
    ///
    /// # Errors
    /// Returns a distinct error when model invocation is disabled or the definition is invalid.
    pub fn load_for_model(&self, name: &str) -> Result<LoadedSkill, SkillLoadError> {
        if let Some(entry) = self.entries.iter().find(|entry| entry.name == name) {
            if entry.disable_model_invocation {
                return Err(SkillLoadError::Disabled);
            }
            return self.load(name);
        }
        if self
            .invalid_definition_names
            .iter()
            .any(|invalid| invalid == name)
        {
            return Err(SkillLoadError::InvalidDefinition);
        }
        Err(SkillLoadError::NotFound)
    }
}

impl DiscoveryState {
    fn fixed_roots(
        project_root: Option<&Path>,
        user_root: Option<&Path>,
        directory_limit: usize,
    ) -> Self {
        let mut discovery = Self::default();
        let mut priority = 0;

        for (scope, root) in [
            (SkillScope::Project, project_root),
            (SkillScope::User, user_root),
        ] {
            let Some(root) = root else {
                continue;
            };
            if scope == SkillScope::Project && hull_store::validate_project_root(root).is_err() {
                discovery.push_incomplete(root, "Project folder changed or is unavailable.");
                continue;
            }
            let folders = match scope {
                SkillScope::Project => project_folders(root),
                _ => vec![root.to_path_buf()],
            };
            for skills_root in folders.iter().flat_map(|folder| {
                [".agents/skills", ".claude/skills"].map(|relative| folder.join(relative))
            }) {
                if scope == SkillScope::Project
                    && fs::canonicalize(&skills_root)
                        .is_ok_and(|resolved| !resolved.starts_with(root))
                {
                    discovery.push_incomplete(
                        &skills_root,
                        "Skill folder resolves outside the registered project.",
                    );
                    priority += 1;
                    continue;
                }
                let source_id = SkillSourceId(format!("fixed:{}", skills_root.display()));
                let source = DiscoverySource {
                    id: &source_id,
                    scope,
                    priority,
                    confine: (scope == SkillScope::Project).then_some(root),
                };
                discovery.discover_root(&skills_root, &source, directory_limit);
                priority += 1;
            }
        }

        discovery.append_builtins(priority);
        discovery
    }

    fn append_builtins(&mut self, priority: usize) {
        self.candidates.extend(
            BUILTIN_SKILLS
                .iter()
                .map(|(name, description, _)| Candidate {
                    metadata: SkillMetadata {
                        name: (*name).to_owned(),
                        description: (*description).to_owned(),
                        source: PathBuf::from(format!("hull:skill/{name}")),
                        scope: SkillScope::BuiltIn,
                        source_id: SkillSourceId("builtin".to_owned()),
                        definition_hash: None,
                        disable_model_invocation: false,
                        shadowed_sources: Vec::new(),
                        linked: false,
                    },
                    priority,
                }),
        );
    }

    fn push_incomplete(&mut self, source: &Path, message: impl Into<String>) {
        self.diagnostics.push(SkillDiagnostic {
            source: source.to_path_buf(),
            message: message.into(),
            kind: SkillDiagnosticKind::IncompleteDiscovery,
        });
    }

    fn discover_root(
        &mut self,
        skills_root: &Path,
        source: &DiscoverySource<'_>,
        directory_limit: usize,
    ) {
        let Some(entries) = self.open_skill_directory(skills_root) else {
            return;
        };
        for directory in self.scan_skill_directory_entries(skills_root, entries, directory_limit) {
            self.discover_skill(&directory, source);
        }
    }

    fn scan_skill_directory_entries(
        &mut self,
        skills_root: &Path,
        mut raw_entries: fs::ReadDir,
        directory_limit: usize,
    ) -> Vec<PathBuf> {
        // Cap raw reads at the slot limit plus one staging entry and one overflow probe.
        let raw_entry_limit = directory_limit
            .saturating_add(1)
            .min(MAX_DISCOVERED_DIRECTORIES + 1);
        let mut eligible_entries = 0;
        let mut directories = Vec::new();
        for entry in raw_entries.by_ref().take(raw_entry_limit) {
            match Self::classify_skill_directory_entry(entry, skills_root) {
                SkillDirectoryScanEntry::ReservedStaging => continue,
                SkillDirectoryScanEntry::Directory(path) => {
                    eligible_entries += 1;
                    if eligible_entries > directory_limit {
                        break;
                    }
                    directories.push(path);
                }
                SkillDirectoryScanEntry::DanglingLink(path) => {
                    eligible_entries += 1;
                    if eligible_entries > directory_limit {
                        break;
                    }
                    self.diagnostics.push(SkillDiagnostic {
                        source: path,
                        message: "skill link points to a folder that does not exist".into(),
                        kind: SkillDiagnosticKind::Definition,
                    });
                }
                SkillDirectoryScanEntry::Other => {
                    eligible_entries += 1;
                    if eligible_entries > directory_limit {
                        break;
                    }
                }
                SkillDirectoryScanEntry::Unreadable {
                    path,
                    error,
                    context,
                } => {
                    eligible_entries += 1;
                    if eligible_entries > directory_limit {
                        break;
                    }
                    self.push_incomplete(&path, format!("{context}: {error}"));
                }
            }
        }
        if eligible_entries > directory_limit {
            self.push_incomplete(
                skills_root,
                "skill directory entry scan limit reached; additional skills may be missing",
            );
        } else if raw_entries.next().is_some() {
            self.push_incomplete(
                skills_root,
                "skill directory raw-entry scan limit reached; additional skills may be missing",
            );
        }
        directories.sort();
        directories
    }

    fn classify_skill_directory_entry(
        entry: std::io::Result<fs::DirEntry>,
        skills_root: &Path,
    ) -> SkillDirectoryScanEntry {
        match entry {
            Ok(entry) => match entry.file_type() {
                Ok(file_type)
                    if file_type.is_dir()
                        && !file_type.is_symlink()
                        && entry.file_name().to_str().is_some_and(|name| {
                            name.starts_with(RESERVED_STAGING_DIRECTORY_PREFIX)
                        }) =>
                {
                    SkillDirectoryScanEntry::ReservedStaging
                }
                Ok(file_type) if file_type.is_dir() => {
                    SkillDirectoryScanEntry::Directory(entry.path())
                }
                // Claude Code and Codex follow a linked skill folder.
                Ok(file_type) if file_type.is_symlink() => match fs::metadata(entry.path()) {
                    Ok(target) if target.is_dir() => {
                        SkillDirectoryScanEntry::Directory(entry.path())
                    }
                    Ok(_) => SkillDirectoryScanEntry::Other,
                    Err(_) => SkillDirectoryScanEntry::DanglingLink(entry.path()),
                },
                Ok(_) => SkillDirectoryScanEntry::Other,
                Err(error) => SkillDirectoryScanEntry::Unreadable {
                    path: entry.path(),
                    error,
                    context: "skill directory could not be inspected",
                },
            },
            Err(error) => SkillDirectoryScanEntry::Unreadable {
                path: skills_root.to_path_buf(),
                error,
                context: "skill directory entry could not be read",
            },
        }
    }

    fn open_skill_directory(&mut self, skills_root: &Path) -> Option<fs::ReadDir> {
        let metadata = match fs::metadata(skills_root) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
            Err(error) => {
                self.push_incomplete(
                    skills_root,
                    format!("skills directory could not be inspected: {error}"),
                );
                return None;
            }
        };
        if !metadata.is_dir() {
            return None;
        }
        match fs::read_dir(skills_root) {
            Ok(entries) => Some(entries),
            Err(error) => {
                self.push_incomplete(
                    skills_root,
                    format!("skills directory could not be read: {error}"),
                );
                None
            }
        }
    }

    fn discover_skill(&mut self, directory: &Path, source: &DiscoverySource<'_>) {
        // The real folder, so a skill reached through two links loads once.
        let Ok(folder) = fs::canonicalize(directory) else {
            return;
        };
        let path = folder.join("SKILL.md");
        if self
            .candidates
            .iter()
            .any(|candidate| candidate.metadata.source == path)
        {
            return;
        }
        let linked = fs::symlink_metadata(directory).is_ok_and(|entry| entry.is_symlink());
        let Some((frontmatter, definition_hash)) = self.read_frontmatter(&path) else {
            return;
        };
        if linked
            && source.confine.is_some_and(|root| {
                !fs::canonicalize(root).is_ok_and(|root| folder.starts_with(root))
            })
        {
            self.diagnostics.push(SkillDiagnostic {
                source: directory.join("SKILL.md"),
                message: "skill link leads outside the project and was not loaded".into(),
                kind: SkillDiagnosticKind::Definition,
            });
            return;
        }
        let name = frontmatter
            .name
            .filter(|name| !name.trim().is_empty())
            .or_else(|| directory.file_name()?.to_str().map(str::to_owned))
            .unwrap_or_default();
        if !metadata::valid_name(&name) {
            self.diagnostics.push(SkillDiagnostic {
                source: path,
                message: "skill name must use lowercase letters, digits and hyphens".into(),
                kind: SkillDiagnosticKind::Definition,
            });
            return;
        }
        let description = frontmatter.description.unwrap_or_default();
        self.candidates.push(Candidate {
            metadata: SkillMetadata {
                name,
                description: description.trim().to_owned(),
                source: path,
                scope: source.scope,
                source_id: source.id.clone(),
                definition_hash: Some(definition_hash),
                disable_model_invocation: frontmatter.disable_model_invocation,
                shadowed_sources: Vec::new(),
                linked,
            },
            priority: source.priority,
        });
    }

    fn read_frontmatter(&mut self, source: &Path) -> Option<(metadata::Frontmatter, ContentHash)> {
        match fs::symlink_metadata(source) {
            Ok(file_metadata)
                if file_metadata.is_file() && !file_metadata.file_type().is_symlink() => {}
            Ok(file_metadata) => {
                let message = if file_metadata.file_type().is_symlink() {
                    "skill metadata file is a symlink and was ignored"
                } else {
                    "skill metadata path is not a regular file"
                };
                self.diagnostics.push(SkillDiagnostic {
                    source: source.to_path_buf(),
                    message: message.into(),
                    kind: SkillDiagnosticKind::Definition,
                });
                return None;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
            Err(error) => {
                self.push_incomplete(
                    source,
                    format!("skill metadata could not be inspected: {error}"),
                );
                return None;
            }
        }
        match metadata::read_frontmatter(source) {
            Ok(metadata) => Some(metadata),
            Err(error) => {
                let (message, kind) =
                    metadata::metadata_read_diagnostic(error, &mut self.invalid_definition_names);
                self.diagnostics.push(SkillDiagnostic {
                    source: source.to_path_buf(),
                    message,
                    kind,
                });
                None
            }
        }
    }
}

#[cfg(test)]
mod tests;
