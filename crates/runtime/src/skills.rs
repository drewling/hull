//! Project-scoped skill discovery with metadata-only indexes and explicit body loading.
//!
//! Discovery reads only YAML frontmatter. A skill body or supporting resource is read only after
//! the selected skill is explicitly loaded. Call [`SkillRegistry::discover`] again to refresh the
//! filesystem snapshot; the registry does not retain file contents.

pub mod discovery;
mod index;
pub(crate) mod management;
mod metadata;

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
const MAX_INDEX_BYTES: usize = 12 * 1024;
const BUILTIN_SKILLS: &[(&str, &str, &str)] = &[
    (
        "hull-team",
        "Coordinate projects, leads and seats in Hull.",
        include_str!("skills/hull-team.txt"),
    ),
    (
        "hull-work",
        "Carry out, report and finish an assignment in Hull.",
        include_str!("skills/hull-work.txt"),
    ),
    (
        "hull-questions",
        "Handle questions, Away decisions and interrupted work in Hull.",
        include_str!("skills/hull-questions.txt"),
    ),
];

pub(crate) fn builtin_skill_body(key: &str) -> Option<&'static str> {
    BUILTIN_SKILLS
        .iter()
        .find(|(name, _, _)| *name == key)
        .map(|(_, _, body)| *body)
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
    /// Visible skills beyond the listing cap.
    pub omitted: usize,
    pub discovery_incomplete: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SkillRegistry {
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

struct Candidate {
    metadata: SkillMetadata,
    priority: usize,
}

struct DiscoverySource<'a> {
    id: &'a SkillSourceId,
    scope: SkillScope,
    priority: usize,
}

enum SkillDirectoryScanEntry {
    ReservedStaging,
    Directory(PathBuf),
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
    /// user `.agents`, then user `.claude`. A missing root or skills directory is valid.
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

    pub(crate) fn discover_managed(
        roots: &[management::SkillSourceRoot],
        disabled: &[SkillDefinitionIdentity],
        directory_limit: usize,
    ) -> Self {
        management::discover(roots, disabled, directory_limit)
    }

    fn from_candidates(
        candidates: Vec<Candidate>,
        disabled: &[SkillDefinitionIdentity],
        mut diagnostics: Vec<SkillDiagnostic>,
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
                existing
                    .shadowed_sources
                    .push(candidate.metadata.source.clone());
                diagnostics.push(SkillDiagnostic {
                    source: candidate.metadata.source,
                    message: format!(
                        "duplicate skill `{name}` is shadowed by a higher-priority source"
                    ),
                    kind: SkillDiagnosticKind::Definition,
                });
            } else {
                chosen.insert(name, candidate.metadata);
            }
        }
        Self {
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
            let body = BUILTIN_SKILLS
                .iter()
                .find(|(name, _, _)| *name == metadata.name)
                .map(|(_, _, body)| (*body).to_owned())
                .ok_or(SkillLoadError::Changed)?;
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

        'roots: for (scope, root) in [
            (SkillScope::Project, project_root),
            (SkillScope::User, user_root),
        ] {
            let Some(root) = root else {
                continue;
            };
            if scope == SkillScope::Project && hull_store::validate_project_root(root).is_err() {
                discovery.push_incomplete(root, "Project folder changed or is unavailable.");
                break 'roots;
            }
            for folder in [".agents/skills", ".claude/skills"] {
                let skills_root = root.join(folder);
                if scope == SkillScope::Project
                    && fs::canonicalize(&skills_root)
                        .is_ok_and(|resolved| !resolved.starts_with(root))
                {
                    discovery.push_incomplete(
                        &skills_root,
                        "Skill folder resolves outside the registered project.",
                    );
                    break 'roots;
                }
                let source_id = SkillSourceId(format!("fixed:{}", skills_root.display()));
                let source = DiscoverySource {
                    id: &source_id,
                    scope,
                    priority,
                };
                let candidate_start = discovery.candidates.len();
                let diagnostic_start = discovery.diagnostics.len();
                discovery.discover_root(&skills_root, &source, directory_limit);
                if discovery.has_incomplete_since(diagnostic_start) {
                    // An unseen definition in this source could shadow any lower-priority skill.
                    // Discard this incomplete source and stop before admitting those candidates.
                    discovery.candidates.truncate(candidate_start);
                    break 'roots;
                }
                priority += 1;
            }
        }

        if !discovery.is_incomplete() {
            discovery.append_builtins(priority);
        }
        discovery
    }

    fn has_incomplete_since(&self, start: usize) -> bool {
        self.diagnostics
            .iter()
            .skip(start)
            .any(|diagnostic| diagnostic.kind == SkillDiagnosticKind::IncompleteDiscovery)
    }

    fn is_incomplete(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.kind == SkillDiagnosticKind::IncompleteDiscovery)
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
        let Some(directories) = self.skill_directories(skills_root, directory_limit) else {
            return;
        };
        for directory in directories {
            self.discover_skill(&directory, source);
        }
    }

    fn skill_directories(
        &mut self,
        skills_root: &Path,
        directory_limit: usize,
    ) -> Option<Vec<PathBuf>> {
        let entries = self.open_skill_directory(skills_root)?;
        Some(self.scan_skill_directory_entries(skills_root, entries, directory_limit))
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
                Ok(file_type) if file_type.is_dir() && !file_type.is_symlink() => {
                    SkillDirectoryScanEntry::Directory(entry.path())
                }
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
        let metadata = match fs::symlink_metadata(skills_root) {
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
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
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
        let path = directory.join("SKILL.md");
        let Some((frontmatter, definition_hash)) = self.read_frontmatter(&path) else {
            return;
        };
        let Some(name) = frontmatter.name else {
            self.diagnostics.push(SkillDiagnostic {
                source: path,
                message: "skill metadata requires non-empty `name` and `description`".into(),
                kind: SkillDiagnosticKind::Definition,
            });
            return;
        };
        let Some(description) = frontmatter.description else {
            self.invalid_definition_names.push(name);
            self.diagnostics.push(SkillDiagnostic {
                source: path,
                message: "skill metadata requires non-empty `name` and `description`".into(),
                kind: SkillDiagnosticKind::Definition,
            });
            return;
        };
        if !metadata::valid_name(&name) || description.trim().is_empty() {
            if metadata::valid_name(&name) {
                self.invalid_definition_names.push(name);
            }
            self.diagnostics.push(SkillDiagnostic {
                source: path,
                message: "skill metadata has an invalid name or empty description".into(),
                kind: SkillDiagnosticKind::Definition,
            });
            return;
        }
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
