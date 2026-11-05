//! Project-scoped skill discovery with metadata-only indexes and explicit body loading.
//!
//! Discovery reads only YAML frontmatter. A skill body or supporting resource is read only after
//! the selected skill is explicitly loaded. Call [`SkillRegistry::discover`] again to refresh the
//! filesystem snapshot; the registry does not retain file contents.

use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};
use thiserror::Error;

const MAX_DISCOVERED_DIRECTORIES: usize = 512;
const MAX_FRONTMATTER_BYTES: usize = 16 * 1024;
const MAX_SKILL_BODY_BYTES: u64 = 256 * 1024;
const MAX_INDEX_BYTES: usize = 12 * 1024;
const MAX_INDEX_DESCRIPTION_CHARS: usize = 320;
const MAX_SKILL_LIST_ENTRIES: usize = 50;
const MAX_SKILL_LIST_DESCRIPTION_CHARS: usize = 120;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SkillScope {
    Project,
    User,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SkillMetadata {
    pub name: String,
    pub description: String,
    pub source: PathBuf,
    pub scope: SkillScope,
    /// `true` skills remain explicitly loadable but are excluded from model invocation indexes.
    pub disable_model_invocation: bool,
    /// Lower-priority definitions with the same name, retained for visible collision diagnostics.
    pub shadowed_sources: Vec<PathBuf>,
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

#[derive(Debug)]
enum MetadataReadError {
    Io(std::io::Error),
    MissingFrontmatter,
    TooLarge,
    Invalid(Option<String>),
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Frontmatter {
    name: Option<String>,
    description: Option<String>,
    #[serde(rename = "disable-model-invocation")]
    disable_model_invocation: bool,
}

struct Candidate {
    metadata: SkillMetadata,
    priority: usize,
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
        let mut candidates = Vec::new();
        let mut diagnostics = Vec::new();
        let mut invalid_definition_names = Vec::new();
        let mut priority = 0;

        'roots: for (scope, root) in [
            (SkillScope::Project, project_root),
            (SkillScope::User, user_root),
        ] {
            let Some(root) = root else {
                continue;
            };
            for folder in [".agents/skills", ".claude/skills"] {
                let skills_root = root.join(folder);
                let candidate_start = candidates.len();
                let diagnostic_start = diagnostics.len();
                discover_from_root(
                    &skills_root,
                    scope,
                    priority,
                    directory_limit,
                    &mut candidates,
                    &mut diagnostics,
                    &mut invalid_definition_names,
                );
                if diagnostics[diagnostic_start..]
                    .iter()
                    .any(|diagnostic| diagnostic.kind == SkillDiagnosticKind::IncompleteDiscovery)
                {
                    // An unseen definition in this source could shadow any lower-priority skill.
                    // Discard this incomplete source and stop before admitting those candidates.
                    candidates.truncate(candidate_start);
                    break 'roots;
                }
                priority += 1;
            }
        }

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
            diagnostics,
            invalid_definition_names,
        }
    }

    #[must_use]
    pub fn entries(&self) -> &[SkillMetadata] {
        &self.entries
    }

    #[must_use]
    pub fn diagnostics(&self) -> &[SkillDiagnostic] {
        &self.diagnostics
    }

    /// Returns bounded metadata for skills that permit model invocation.
    #[must_use]
    pub fn list(&self) -> SkillListPage {
        let mut entries = Vec::new();
        let mut omitted = 0;
        for entry in self
            .entries
            .iter()
            .filter(|entry| !entry.disable_model_invocation)
        {
            if entries.len() == MAX_SKILL_LIST_ENTRIES {
                omitted += 1;
                continue;
            }
            let description = entry
                .description
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(MAX_SKILL_LIST_DESCRIPTION_CHARS)
                .collect();
            entries.push(SkillListEntry {
                name: entry.name.clone(),
                description,
                scope: entry.scope,
            });
        }

        let discovery_incomplete = self
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.kind == SkillDiagnosticKind::IncompleteDiscovery);

        SkillListPage {
            entries,
            omitted,
            discovery_incomplete,
        }
    }

    /// Returns the bounded metadata-only index supplied to the model.
    #[must_use]
    pub fn model_index(&self) -> String {
        let mut index = String::from(
            "Available skills. Use skill without a name to list metadata or pass a name to load one explicitly:\n",
        );
        let mut omitted = 0;
        for entry in &self.entries {
            if entry.disable_model_invocation {
                continue;
            }
            let description = entry
                .description
                .chars()
                .take(MAX_INDEX_DESCRIPTION_CHARS)
                .collect::<String>();
            let line = format!("- {}: {}\n", entry.name, description);
            if index.len().saturating_add(line.len()) > MAX_INDEX_BYTES {
                omitted += 1;
                continue;
            }
            index.push_str(&line);
        }
        if omitted > 0 {
            let _ = writeln!(
                index,
                "- {omitted} additional skills omitted from this index."
            );
        }
        let mut diagnostics_omitted = 0;
        let mut wrote_diagnostic_heading = false;
        for diagnostic in self
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.kind == SkillDiagnosticKind::Definition)
        {
            let line = format!(
                "- Skill definition at {}: {}\n",
                diagnostic.source.display(),
                diagnostic.message
            );
            let heading = if wrote_diagnostic_heading {
                ""
            } else {
                "\nSkill definition issues:\n"
            };
            if index.len().saturating_add(heading.len() + line.len()) > MAX_INDEX_BYTES {
                diagnostics_omitted += 1;
                continue;
            }
            index.push_str(heading);
            index.push_str(&line);
            wrote_diagnostic_heading = true;
        }
        if diagnostics_omitted > 0 {
            let line =
                format!("- {diagnostics_omitted} additional skill definition issues omitted.\n");
            if index.len().saturating_add(line.len()) <= MAX_INDEX_BYTES {
                index.push_str(&line);
            }
        }
        if self
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.kind == SkillDiagnosticKind::IncompleteDiscovery)
        {
            index.push_str(
                "- Skill discovery is incomplete; additional skills may be missing. Treat this index as partial.\n",
            );
        }
        index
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
        let skills_root = metadata
            .source
            .parent()
            .and_then(Path::parent)
            .ok_or(SkillLoadError::Changed)?;
        let body = read_skill_body(&metadata.source, skills_root, name)?;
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

fn discover_from_root(
    skills_root: &Path,
    scope: SkillScope,
    priority: usize,
    directory_limit: usize,
    candidates: &mut Vec<Candidate>,
    diagnostics: &mut Vec<SkillDiagnostic>,
    invalid_definition_names: &mut Vec<String>,
) {
    match fs::symlink_metadata(skills_root) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
        Ok(_) => return,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => {
            diagnostics.push(SkillDiagnostic {
                source: skills_root.to_path_buf(),
                message: format!("skills directory could not be inspected: {error}"),
                kind: SkillDiagnosticKind::IncompleteDiscovery,
            });
            return;
        }
    }

    let entries = match fs::read_dir(skills_root) {
        Ok(entries) => entries,
        Err(error) => {
            diagnostics.push(SkillDiagnostic {
                source: skills_root.to_path_buf(),
                message: format!("skills directory could not be read: {error}"),
                kind: SkillDiagnosticKind::IncompleteDiscovery,
            });
            return;
        }
    };
    let mut directories = Vec::new();
    let mut entries = entries;
    for entry in entries.by_ref().take(directory_limit) {
        match entry {
            Ok(entry) => match entry.file_type() {
                Ok(file_type) if file_type.is_dir() && !file_type.is_symlink() => {
                    directories.push(entry.path());
                }
                Ok(_) => {}
                Err(error) => diagnostics.push(SkillDiagnostic {
                    source: entry.path(),
                    message: format!("skill directory could not be inspected: {error}"),
                    kind: SkillDiagnosticKind::IncompleteDiscovery,
                }),
            },
            Err(error) => diagnostics.push(SkillDiagnostic {
                source: skills_root.to_path_buf(),
                message: format!("skill directory entry could not be read: {error}"),
                kind: SkillDiagnosticKind::IncompleteDiscovery,
            }),
        }
    }
    if entries.next().is_some() {
        diagnostics.push(SkillDiagnostic {
            source: skills_root.to_path_buf(),
            message: "skill directory entry scan limit reached; additional skills may be missing"
                .to_owned(),
            kind: SkillDiagnosticKind::IncompleteDiscovery,
        });
    }
    directories.sort();

    for directory in directories {
        discover_skill(
            &directory,
            scope,
            priority,
            candidates,
            diagnostics,
            invalid_definition_names,
        );
    }
}

fn discover_skill(
    directory: &Path,
    scope: SkillScope,
    priority: usize,
    candidates: &mut Vec<Candidate>,
    diagnostics: &mut Vec<SkillDiagnostic>,
    invalid_definition_names: &mut Vec<String>,
) {
    let source = directory.join("SKILL.md");
    match fs::symlink_metadata(&source) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {}
        Ok(_) => return,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => {
            diagnostics.push(SkillDiagnostic {
                source,
                message: format!("skill metadata could not be inspected: {error}"),
                kind: SkillDiagnosticKind::IncompleteDiscovery,
            });
            return;
        }
    }
    match read_frontmatter(&source) {
        Ok(frontmatter) => {
            let Some(name) = frontmatter.name else {
                diagnostics.push(SkillDiagnostic {
                    source,
                    message: "skill metadata requires non-empty `name` and `description`".into(),
                    kind: SkillDiagnosticKind::Definition,
                });
                return;
            };
            let Some(description) = frontmatter.description else {
                invalid_definition_names.push(name);
                diagnostics.push(SkillDiagnostic {
                    source,
                    message: "skill metadata requires non-empty `name` and `description`".into(),
                    kind: SkillDiagnosticKind::Definition,
                });
                return;
            };
            if !valid_name(&name) || description.trim().is_empty() {
                if valid_name(&name) {
                    invalid_definition_names.push(name.clone());
                }
                diagnostics.push(SkillDiagnostic {
                    source,
                    message: "skill metadata has an invalid name or empty description".into(),
                    kind: SkillDiagnosticKind::Definition,
                });
                return;
            }
            candidates.push(Candidate {
                metadata: SkillMetadata {
                    name,
                    description: description.trim().to_owned(),
                    source,
                    scope,
                    disable_model_invocation: frontmatter.disable_model_invocation,
                    shadowed_sources: Vec::new(),
                },
                priority,
            });
        }
        Err(error) => {
            let kind = match &error {
                MetadataReadError::Io(_) | MetadataReadError::TooLarge => {
                    SkillDiagnosticKind::IncompleteDiscovery
                }
                MetadataReadError::MissingFrontmatter | MetadataReadError::Invalid(_) => {
                    SkillDiagnosticKind::Definition
                }
            };
            diagnostics.push(SkillDiagnostic {
                source,
                message: match error {
                    MetadataReadError::Io(error) => {
                        format!("skill metadata could not be read: {error}")
                    }
                    MetadataReadError::MissingFrontmatter => {
                        "skill must start with YAML frontmatter".into()
                    }
                    MetadataReadError::TooLarge => {
                        "skill frontmatter exceeds the discovery limit".into()
                    }
                    MetadataReadError::Invalid(name) => {
                        if let Some(name) = name {
                            invalid_definition_names.push(name);
                        }
                        "skill frontmatter is invalid YAML".into()
                    }
                },
                kind,
            });
        }
    }
}

fn read_frontmatter(path: &Path) -> Result<Frontmatter, MetadataReadError> {
    let file = File::open(path).map_err(MetadataReadError::Io)?;
    let mut bounded = file.take((MAX_FRONTMATTER_BYTES + 1) as u64);
    let mut bytes = Vec::with_capacity(MAX_FRONTMATTER_BYTES + 1);
    bounded
        .read_to_end(&mut bytes)
        .map_err(MetadataReadError::Io)?;
    let content = std::str::from_utf8(&bytes).map_err(|_| MetadataReadError::Invalid(None))?;
    let Some((yaml, _body)) = split_frontmatter(content) else {
        return if bytes.len() > MAX_FRONTMATTER_BYTES {
            Err(MetadataReadError::TooLarge)
        } else {
            Err(MetadataReadError::MissingFrontmatter)
        };
    };
    serde_yaml_ng::from_str(yaml).map_err(|_| MetadataReadError::Invalid(recover_name(yaml)))
}

fn recover_name(yaml: &str) -> Option<String> {
    let name = yaml.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        (key.trim() == "name").then(|| value.trim().trim_matches(['"', '\'']))
    })?;
    valid_name(name).then(|| name.to_owned())
}

fn read_skill_body(
    path: &Path,
    skills_root: &Path,
    expected_name: &str,
) -> Result<String, SkillLoadError> {
    let canonical_root = fs::canonicalize(skills_root).map_err(SkillLoadError::Read)?;
    let skill_dir = path.parent().ok_or(SkillLoadError::Changed)?;
    let canonical_skill_dir = fs::canonicalize(skill_dir).map_err(SkillLoadError::Read)?;
    let canonical_source = fs::canonicalize(path).map_err(SkillLoadError::Read)?;
    if !canonical_skill_dir.starts_with(&canonical_root)
        || !canonical_source.starts_with(&canonical_skill_dir)
    {
        return Err(SkillLoadError::Changed);
    }
    let metadata = fs::metadata(&canonical_source).map_err(SkillLoadError::Read)?;
    if !metadata.is_file() || metadata.len() > MAX_SKILL_BODY_BYTES {
        return Err(SkillLoadError::Changed);
    }
    let content = read_bounded_text(&canonical_source, MAX_SKILL_BODY_BYTES)
        .map_err(SkillLoadError::Read)?
        .ok_or(SkillLoadError::Changed)?;
    let (frontmatter, body) = split_frontmatter(&content).ok_or(SkillLoadError::Changed)?;
    let metadata: Frontmatter =
        serde_yaml_ng::from_str(frontmatter).map_err(|_| SkillLoadError::Changed)?;
    if metadata.name.as_deref() != Some(expected_name)
        || metadata.description.as_deref().is_none_or(str::is_empty)
    {
        return Err(SkillLoadError::Changed);
    }
    Ok(body.to_owned())
}

fn read_bounded_text(path: &Path, max_bytes: u64) -> std::io::Result<Option<String>> {
    let file = File::open(path)?;
    let mut content = String::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_string(&mut content)?;
    if content.len() as u64 > max_bytes {
        Ok(None)
    } else {
        Ok(Some(content))
    }
}

fn split_frontmatter(content: &str) -> Option<(&str, &str)> {
    let first_line_end = content.find('\n')? + 1;
    if content[..first_line_end].trim_end_matches(['\r', '\n']) != "---" {
        return None;
    }
    let rest = &content[first_line_end..];
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        let next_offset = offset + line.len();
        if line.trim_end_matches(['\r', '\n']) == "---" {
            return Some((&rest[..offset], &rest[next_offset..]));
        }
        offset = next_offset;
    }
    if rest[offset..].trim_end_matches(['\r', '\n']) == "---" {
        return Some((&rest[..offset], ""));
    }
    None
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && !name.starts_with('-')
        && !name.ends_with('-')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_skill(
        root: &Path,
        relative: &str,
        name: &str,
        description: &str,
        body: &str,
    ) -> PathBuf {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            format!("---\nname: {name}\ndescription: {description}\n---\n{body}"),
        )
        .unwrap();
        path
    }

    #[test]
    fn project_skill_wins_and_bad_metadata_does_not_hide_valid_entries() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        let user = temp.path().join("user");
        let project_skill = write_skill(
            &project,
            ".agents/skills/review-diff/SKILL.md",
            "review-diff",
            "Review the project changes.",
            "project body",
        );
        write_skill(
            &project,
            ".claude/skills/review-diff/SKILL.md",
            "review-diff",
            "Lower-priority project duplicate.",
            "duplicate body",
        );
        write_skill(
            &user,
            ".agents/skills/review-diff/SKILL.md",
            "review-diff",
            "User duplicate.",
            "user body",
        );
        let malformed = user.join(".claude/skills/incomplete/SKILL.md");
        fs::create_dir_all(malformed.parent().unwrap()).unwrap();
        fs::write(&malformed, "---\nname: incomplete\n---\nbody").unwrap();
        write_skill(
            &user,
            ".agents/skills/manual-only/SKILL.md",
            "manual-only",
            "Manual invocation only.",
            "private procedure",
        );
        let manual_path = user.join(".agents/skills/manual-only/SKILL.md");
        fs::write(
            &manual_path,
            "---\nname: manual-only\ndescription: Manual invocation only.\ndisable-model-invocation: true\n---\nprivate procedure",
        )
        .unwrap();

        let registry = SkillRegistry::discover(Some(&project), Some(&user));
        let skill = registry
            .entries()
            .iter()
            .find(|entry| entry.name == "review-diff")
            .unwrap();
        assert_eq!(skill.source, project_skill);
        assert_eq!(skill.scope, SkillScope::Project);
        assert_eq!(skill.shadowed_sources.len(), 2);
        assert_eq!(registry.diagnostics().len(), 3);
        assert!(
            registry
                .diagnostics()
                .iter()
                .any(|diagnostic| diagnostic.source == malformed)
        );
        let model_index = registry.model_index();
        assert!(model_index.contains("review-diff"));
        assert!(!model_index.contains("manual-only"));
        assert!(model_index.contains(&format!(
            "Skill definition at {}: duplicate skill `review-diff` is shadowed by a higher-priority source",
            project.join(".claude/skills/review-diff/SKILL.md").display()
        )));
        assert!(model_index.contains(&format!(
            "Skill definition at {}: skill metadata requires non-empty `name` and `description`",
            malformed.display()
        )));
        assert!(!model_index.contains("duplicate body"));
        assert!(!model_index.contains("private procedure"));
        assert!(matches!(
            registry.load_for_model("manual-only"),
            Err(SkillLoadError::Disabled)
        ));
        assert!(matches!(
            registry.load_for_model("incomplete"),
            Err(SkillLoadError::InvalidDefinition)
        ));
        assert_eq!(registry.load("review-diff").unwrap().body, "project body");
    }

    #[test]
    fn merged_slice_fixtures_resolve_project_precedence_and_report_incomplete_skill() {
        let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../missions/hull-v2/slices/01-skills-and-commands/fixtures");
        let project = fixtures.join("project");
        let user = fixtures.join("user");
        let registry = SkillRegistry::discover(Some(&project), Some(&user));
        let review = registry
            .entries()
            .iter()
            .find(|entry| entry.name == "review-diff")
            .unwrap();

        assert_eq!(review.scope, SkillScope::Project);
        assert_eq!(review.shadowed_sources.len(), 1);
        assert!(
            registry
                .entries()
                .iter()
                .any(|entry| entry.name == "plan-small-task")
        );
        assert!(registry.diagnostics().iter().any(|diagnostic| {
            diagnostic
                .source
                .ends_with("project/.agents/skills/incomplete/SKILL.md")
        }));
    }

    #[test]
    fn truncated_project_skill_root_does_not_admit_colliding_user_skill() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        let user = temp.path().join("user");
        let project_skills = project.join(".agents/skills");
        fs::create_dir_all(&project_skills).unwrap();

        let omitted_directory = project_skills.join("unseen-project-skill");
        fs::create_dir(&omitted_directory).unwrap();
        fs::write(
            omitted_directory.join("SKILL.md"),
            "---\nname: truncated-collision\ndescription: Project skill.\n---\nproject body",
        )
        .unwrap();
        write_skill(
            &user,
            ".agents/skills/truncated-collision/SKILL.md",
            "truncated-collision",
            "Lower-priority user skill.",
            "user body",
        );

        let registry = SkillRegistry::discover_with_directory_limit(Some(&project), Some(&user), 0);

        assert!(
            registry
                .entries()
                .iter()
                .all(|entry| entry.name != "truncated-collision")
        );
        assert!(registry.diagnostics().iter().any(|diagnostic| {
            diagnostic.kind == SkillDiagnosticKind::IncompleteDiscovery
                && diagnostic.source == project_skills
        }));
    }

    #[test]
    fn project_skill_discovery_isolated_between_roots() {
        let temp = tempfile::tempdir().unwrap();
        let project_a = temp.path().join("project-a");
        let project_b = temp.path().join("project-b");
        write_skill(
            &project_a,
            ".agents/skills/only-a/SKILL.md",
            "only-a",
            "Only for project A.",
            "A body",
        );
        write_skill(
            &project_b,
            ".agents/skills/only-b/SKILL.md",
            "only-b",
            "Only for project B.",
            "B body",
        );
        let registry_a = SkillRegistry::discover(Some(&project_a), None);
        let registry_b = SkillRegistry::discover(Some(&project_b), None);

        assert!(
            registry_a
                .entries()
                .iter()
                .any(|entry| entry.name == "only-a")
        );
        assert!(
            !registry_a
                .entries()
                .iter()
                .any(|entry| entry.name == "only-b")
        );
        assert!(
            registry_b
                .entries()
                .iter()
                .any(|entry| entry.name == "only-b")
        );
        assert!(
            !registry_b
                .entries()
                .iter()
                .any(|entry| entry.name == "only-a")
        );
    }

    #[test]
    fn loading_rereads_the_body_and_resources_stay_inside_the_skill_directory() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        let skill_file = write_skill(
            &project,
            ".agents/skills/inspect/SKILL.md",
            "inspect",
            "Inspect a project.",
            "first body",
        );
        let resource = skill_file.parent().unwrap().join("reference.md");
        fs::write(&resource, "supporting reference").unwrap();
        let outside = project.join("outside.md");
        fs::write(&outside, "outside the skill").unwrap();
        let registry = SkillRegistry::discover(Some(&project), None);
        fs::write(
            &skill_file,
            "---\nname: inspect\ndescription: Inspect a project.\n---\nrefreshed body",
        )
        .unwrap();
        assert_eq!(registry.load("inspect").unwrap().body, "refreshed body");
    }

    #[test]
    fn metadata_discovery_stops_at_frontmatter_even_when_the_body_is_large() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        let body = "x".repeat(MAX_FRONTMATTER_BYTES * 2);
        write_skill(
            &project,
            ".agents/skills/large-body/SKILL.md",
            "large-body",
            "A skill with a body larger than the metadata read limit.",
            &body,
        );

        let registry = SkillRegistry::discover(Some(&project), None);

        assert_eq!(registry.entries().len(), 1);
        assert_eq!(registry.load("large-body").unwrap().body, body);
    }

    #[cfg(unix)]
    #[test]
    fn loading_refuses_skill_and_resource_symlinks_that_escape_the_skill_directory() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        let skill_file = write_skill(
            &project,
            ".agents/skills/inspect/SKILL.md",
            "inspect",
            "Inspect a project.",
            "safe body",
        );
        let skill_dir = skill_file.parent().unwrap();
        let outside = project.join("outside.md");
        fs::write(
            &outside,
            "---\nname: inspect\ndescription: Outside skill.\n---\noutside body",
        )
        .unwrap();
        let registry = SkillRegistry::discover(Some(&project), None);
        std::os::unix::fs::symlink(&outside, skill_dir.join("reference.md")).unwrap();

        fs::remove_file(&skill_file).unwrap();
        std::os::unix::fs::symlink(&outside, &skill_file).unwrap();
        assert!(matches!(
            registry.load("inspect"),
            Err(SkillLoadError::Changed)
        ));
    }

    #[test]
    fn skills_beyond_the_former_registry_limit_remain_indexed_and_loadable() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        for index in 0..66 {
            let name = format!("skill-{index}");
            write_skill(
                &project,
                &format!(".agents/skills/{name}/SKILL.md"),
                &name,
                "A small skill.",
                "body",
            );
        }
        let registry = SkillRegistry::discover(Some(&project), None);
        assert_eq!(registry.entries().len(), 66);
        let index = registry.model_index();
        assert!(index.contains("- skill-65: A small skill."));
        assert!(!index.contains("additional skills omitted"));
        assert_eq!(registry.load_for_model("skill-65").unwrap().body, "body");
    }

    #[test]
    fn model_index_reports_only_skills_excluded_by_its_byte_bound() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        let skill_count = MAX_INDEX_BYTES / MAX_INDEX_DESCRIPTION_CHARS + 5;
        let description = "x".repeat(MAX_INDEX_DESCRIPTION_CHARS);
        for index in 0..skill_count {
            let name = format!("skill-{index:02}");
            write_skill(
                &project,
                &format!(".agents/skills/{name}/SKILL.md"),
                &name,
                &description,
                "body",
            );
        }
        let registry = SkillRegistry::discover(Some(&project), None);
        let index = registry.model_index();
        let indexed_count = index
            .lines()
            .filter(|line| line.starts_with("- skill-"))
            .count();
        let byte_omissions = skill_count - indexed_count;

        assert!(byte_omissions > 0);
        assert!(index.contains(&format!(
            "- {byte_omissions} additional skills omitted from this index."
        )));
        assert!(index.len() <= MAX_INDEX_BYTES + 128);
    }
}
