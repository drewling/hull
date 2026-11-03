//! Project-scoped discovery and deterministic expansion for prompt-backed slash commands.
//!
//! Built-ins take precedence over custom commands, which take precedence over skill shortcuts.
//! Command bodies are read only when invoked, and file references are resolved beneath the active
//! project root. This module never evaluates shell substitutions or executes commands.

use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};

use crate::skills::{SkillDiagnosticKind, SkillMetadata, SkillRegistry, SkillScope};
use thiserror::Error;

const MAX_COMMAND_BYTES: u64 = 128 * 1024;
const MAX_COMMAND_METADATA_BYTES: usize = 8 * 1024;
// Three bytes are enough to validate a four-byte UTF-8 scalar split at the cap.
const MAX_COMMAND_METADATA_READ_BYTES: u64 = 8 * 1024 + 3;
const MAX_ARGUMENTS: usize = 64;
const MAX_ARGUMENT_BYTES: usize = 16 * 1024;
const MAX_CONTEXT_BYTES: usize = 256 * 1024;
const DEFAULT_MAX_CUSTOM_COMMANDS: usize = 4_096;
const MAX_CUSTOM_COMMANDS: usize = 8_192;
const DEFAULT_MAX_DIRECTORY_ENTRIES: usize = 4_096;
const MAX_DIRECTORY_ENTRIES: usize = 8_192;
const MAX_COMMAND_DIAGNOSTICS: usize = 256;

/// Bounds command file scanning and retained custom entries for one discovery call.
///
/// Values are clamped to hard ceilings so callers can tune the resource budget without making
/// discovery unbounded. Truncated discovery is reported through
/// [`CommandRegistry::incomplete_discovery_warning`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CommandDiscoveryLimits {
    /// Maximum custom command definitions retained across project and user sources.
    pub max_custom_commands: usize,
    /// Maximum directory entries inspected in each command source directory.
    pub max_entries_per_directory: usize,
}

impl Default for CommandDiscoveryLimits {
    fn default() -> Self {
        Self {
            max_custom_commands: DEFAULT_MAX_CUSTOM_COMMANDS,
            max_entries_per_directory: DEFAULT_MAX_DIRECTORY_ENTRIES,
        }
    }
}

impl CommandDiscoveryLimits {
    fn bounded(self) -> Self {
        Self {
            max_custom_commands: self.max_custom_commands.clamp(1, MAX_CUSTOM_COMMANDS),
            max_entries_per_directory: self
                .max_entries_per_directory
                .clamp(1, MAX_DIRECTORY_ENTRIES),
        }
    }
}

const BUILT_INS: &[(&str, &str)] = &[
    (
        "clear",
        "Clear the current view while keeping durable history",
    ),
    ("compact", "Compact the current conversation"),
    (
        "compact-saved",
        "List saved compaction IDs locally without running them",
    ),
    (
        "compact-retry",
        "Retry a saved compaction by ID; without a receipt, the provider call may repeat",
    ),
    ("help", "Show available commands and shortcuts"),
    (
        "init",
        "Preview project instructions without overwriting files",
    ),
    ("model", "Choose the model for the current work"),
    ("undo", "Undo the last supported operation"),
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CommandScope {
    Project,
    User,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CommandKind {
    BuiltIn,
    Custom,
    Skill,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandEntry {
    pub name: String,
    pub description: String,
    pub source: Option<PathBuf>,
    pub kind: CommandKind,
    pub scope: Option<CommandScope>,
    /// Lower-priority definitions that lose this name are retained for honest discovery.
    pub shadowed_sources: Vec<PathBuf>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandDiagnostic {
    pub source: PathBuf,
    pub message: String,
    pub kind: CommandDiagnosticKind,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
/// Identifies a definition warning versus an incomplete discovery result.
pub enum CommandDiagnosticKind {
    Definition,
    IncompleteDiscovery,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CommandRegistry {
    entries: Vec<CommandEntry>,
    diagnostics: Vec<CommandDiagnostic>,
    skills: SkillRegistry,
    project_root: Option<PathBuf>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandInvocation {
    pub entry: CommandEntry,
    pub arguments: Vec<String>,
    pub original_message: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExpandedCommand {
    pub entry: CommandEntry,
    pub original_message: String,
    /// This labeled prompt layer is intended to be prepended to the original user message.
    pub instruction_layer: String,
}

/// A user-requested conversation compaction command.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CompactCommand {
    /// Optional user guidance for the summary. This is never sent as a transcript message.
    pub what_to_keep: Option<String>,
}

/// A read-only page request, never permission to execute a saved compaction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SavedCompactQuery {
    pub after: Option<hull_core::CommandId>,
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum CommandError {
    #[error("command is not available")]
    NotFound,
    #[error("built-in command is not a prompt template")]
    BuiltIn,
    #[error("command arguments are malformed")]
    InvalidArguments,
    #[error("command content is missing or changed")]
    Changed,
    #[error("command content could not be read")]
    Read,
    #[error("command context file is unsafe or unavailable")]
    ContextFile,
    #[error("command context exceeds the size limit")]
    TooLarge,
}

struct Candidate {
    entry: CommandEntry,
    priority: usize,
}

fn append_skill_diagnostics(skills: &SkillRegistry, diagnostics: &mut Vec<CommandDiagnostic>) {
    for diagnostic in skills.diagnostics() {
        push_diagnostic(
            diagnostics,
            CommandDiagnostic {
                source: diagnostic.source.clone(),
                message: format!("skill shortcut: {}", diagnostic.message),
                kind: match diagnostic.kind {
                    SkillDiagnosticKind::Definition => CommandDiagnosticKind::Definition,
                    SkillDiagnosticKind::IncompleteDiscovery => {
                        CommandDiagnosticKind::IncompleteDiscovery
                    }
                },
            },
        );
    }
}

impl CommandRegistry {
    /// Discover prompt commands in precedence order and combine them with built-ins and skills.
    ///
    /// A project `.agents` command wins over project `.claude`, followed by user `.agents` and
    /// user `.claude`. Built-ins always win over custom commands, and custom commands win over
    /// skill shortcuts. Losing paths remain on the winning entry for palette diagnostics.
    #[must_use]
    pub fn discover(
        project_root: Option<&Path>,
        user_root: Option<&Path>,
        skills: &SkillRegistry,
    ) -> Self {
        Self::discover_with_limits(
            project_root,
            user_root,
            skills,
            CommandDiscoveryLimits::default(),
        )
    }

    /// Discovers command definitions with an explicit, hard-capped resource budget.
    #[must_use]
    pub fn discover_with_limits(
        project_root: Option<&Path>,
        user_root: Option<&Path>,
        skills: &SkillRegistry,
        limits: CommandDiscoveryLimits,
    ) -> Self {
        let limits = limits.bounded();
        let mut diagnostics = Vec::new();
        let (mut candidates, discovery_truncated) =
            discover_candidates(project_root, user_root, limits, &mut diagnostics);
        append_skill_diagnostics(skills, &mut diagnostics);

        candidates.sort_by(|left, right| {
            left.priority
                .cmp(&right.priority)
                .then_with(|| left.entry.name.cmp(&right.entry.name))
                .then_with(|| left.entry.source.cmp(&right.entry.source))
        });

        let builtins = BUILT_INS
            .iter()
            .map(|(name, description)| {
                (
                    (*name).to_owned(),
                    CommandEntry {
                        name: (*name).to_owned(),
                        description: (*description).to_owned(),
                        source: None,
                        kind: CommandKind::BuiltIn,
                        scope: None,
                        shadowed_sources: Vec::new(),
                    },
                )
            })
            .collect::<BTreeMap<_, _>>();
        let mut chosen = builtins;
        for candidate in candidates {
            let name = candidate.entry.name.clone();
            if let Some(winner) = chosen.get_mut(&name) {
                if winner.kind == CommandKind::BuiltIn {
                    if let Some(source) = candidate.entry.source {
                        winner.shadowed_sources.push(source.clone());
                        push_diagnostic(
                            &mut diagnostics,
                            CommandDiagnostic {
                                source,
                                message: format!(
                                    "custom command `/{name}` is shadowed by a built-in"
                                ),
                                kind: CommandDiagnosticKind::Definition,
                            },
                        );
                    }
                } else if let Some(source) = candidate.entry.source {
                    winner.shadowed_sources.push(source.clone());
                    push_diagnostic(
                        &mut diagnostics,
                        CommandDiagnostic {
                            source,
                            message: format!(
                                "duplicate command `/{name}` is shadowed by a higher-priority source"
                            ),
                            kind: CommandDiagnosticKind::Definition,
                        },
                    );
                }
            } else {
                chosen.insert(name, candidate.entry);
            }
        }

        // If a custom source was truncated, an unseen custom definition may shadow any skill.
        // Omitting skill shortcuts is conservative and preserves the documented precedence.
        if !discovery_truncated {
            for skill in skills.entries() {
                let name = skill.name.clone();
                let skill_entry = skill_entry(skill);
                if let Some(winner) = chosen.get_mut(&name) {
                    if let Some(source) = skill_entry.source {
                        winner.shadowed_sources.push(source.clone());
                        push_diagnostic(
                            &mut diagnostics,
                            CommandDiagnostic {
                                source,
                                message: format!(
                                    "skill shortcut `/{name}` is shadowed by a higher-priority command"
                                ),
                                kind: CommandDiagnosticKind::Definition,
                            },
                        );
                    }
                } else {
                    chosen.insert(name, skill_entry);
                }
            }
        }

        let entries = chosen.into_values().collect::<Vec<_>>();
        Self {
            entries,
            diagnostics,
            skills: skills.clone(),
            project_root: project_root.map(Path::to_path_buf),
        }
    }

    #[must_use]
    pub fn project_root(&self) -> Option<&Path> {
        self.project_root.as_deref()
    }

    #[must_use]
    pub fn entries(&self) -> &[CommandEntry] {
        &self.entries
    }

    #[must_use]
    pub fn diagnostics(&self) -> &[CommandDiagnostic] {
        &self.diagnostics
    }

    #[must_use]
    /// Returns a concise warning when the scanner could not inspect every source. This deliberately
    /// avoids claiming a count of commands that were not observed.
    pub fn incomplete_discovery_warning(&self) -> Option<String> {
        let mut messages = self
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.kind == CommandDiagnosticKind::IncompleteDiscovery)
            .map(|diagnostic| diagnostic.message.as_str())
            .collect::<Vec<_>>();
        messages.sort_unstable();
        messages.dedup();
        (!messages.is_empty())
            .then(|| format!("Some commands may be missing: {}.", messages.join("; ")))
    }

    /// Resolve a slash invocation using the longest registered name before parsing its arguments.
    ///
    /// # Errors
    /// Returns [`CommandError::NotFound`] for an unknown slash command and
    /// [`CommandError::InvalidArguments`] for malformed quoting or argument limits.
    pub fn parse(&self, original_message: &str) -> Result<Option<CommandInvocation>, CommandError> {
        let text = original_message.trim_start();
        if !text.starts_with('/') {
            return Ok(None);
        }
        let Some((entry, rest)) = self
            .entries
            .iter()
            .filter_map(|entry| {
                let rest = text.strip_prefix('/')?.strip_prefix(&entry.name)?;
                if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
                    return None;
                }
                Some((entry, rest.trim_start()))
            })
            .max_by_key(|(entry, _)| entry.name.len())
        else {
            return Err(CommandError::NotFound);
        };
        Ok(Some(CommandInvocation {
            entry: entry.clone(),
            arguments: parse_arguments(rest).ok_or(CommandError::InvalidArguments)?,
            original_message: original_message.to_owned(),
        }))
    }

    /// Expand a command or skill shortcut into a labeled instruction layer.
    ///
    /// Built-ins are deliberately not expanded as prompt templates. Skills are loaded through the
    /// same `SkillRegistry` used by model tool calls.
    ///
    /// # Errors
    /// Returns a [`CommandError`] when command content changed, arguments are missing, or a
    /// referenced project file is unavailable or unsafe.
    pub fn expand(
        &self,
        invocation: &CommandInvocation,
        project_root: Option<&Path>,
    ) -> Result<ExpandedCommand, CommandError> {
        let source = invocation.entry.source.as_deref();
        let body = match invocation.entry.kind {
            CommandKind::BuiltIn => return Err(CommandError::BuiltIn),
            CommandKind::Custom => {
                let source = source.ok_or(CommandError::Changed)?;
                let command_root = source.parent().ok_or(CommandError::Changed)?;
                let canonical_root =
                    fs::canonicalize(command_root).map_err(|_| CommandError::Changed)?;
                let canonical_source = fs::canonicalize(source).map_err(|_| CommandError::Read)?;
                if !canonical_source.starts_with(&canonical_root) || !canonical_source.is_file() {
                    return Err(CommandError::Changed);
                }
                read_bounded(&canonical_source, MAX_COMMAND_BYTES)?
            }
            CommandKind::Skill => {
                self.skills
                    .load(&invocation.entry.name)
                    .map_err(|_| CommandError::Changed)?
                    .body
            }
        };
        let expanded = if invocation.entry.kind == CommandKind::Custom {
            expand_arguments(&body, &invocation.arguments)?
        } else {
            body
        };
        let expanded = expand_context_files(&expanded, project_root)?;
        if expanded.len() > MAX_CONTEXT_BYTES {
            return Err(CommandError::TooLarge);
        }
        Ok(ExpandedCommand {
            entry: invocation.entry.clone(),
            original_message: invocation.original_message.clone(),
            instruction_layer: format!(
                "<hull-command name=\"/{}\" source=\"{}\">\n{}\n</hull-command>",
                invocation.entry.name,
                match invocation.entry.scope {
                    Some(CommandScope::Project) => "project",
                    Some(CommandScope::User) => "user",
                    None => "built-in",
                },
                expanded.trim()
            ),
        })
    }
}

/// Recognize the built-in `/compact` command without interpreting its free-form guidance as a
/// prompt or as shell syntax.
///
/// # Errors
/// Returns [`CommandError::TooLarge`] when the optional guidance exceeds the command input bound.
pub fn parse_compact_command(text: &str) -> Result<Option<CompactCommand>, CommandError> {
    let text = text.trim_start();
    let Some(rest) = text.strip_prefix("/compact") else {
        return Ok(None);
    };
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return Ok(None);
    }
    let guidance = rest.trim();
    if guidance.len() > MAX_ARGUMENT_BYTES {
        return Err(CommandError::TooLarge);
    }
    Ok(Some(CompactCommand {
        what_to_keep: (!guidance.is_empty()).then(|| guidance.to_owned()),
    }))
}

/// Recognizes an explicit saved compaction identity, never guidance or a latest request.
///
/// # Errors
/// Returns [`CommandError::InvalidArguments`] unless exactly one valid command ID is supplied.
pub fn parse_compact_retry_command(
    text: &str,
) -> Result<Option<hull_core::CommandId>, CommandError> {
    let Some(rest) = text.trim_start().strip_prefix("/compact-retry") else {
        return Ok(None);
    };
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return Ok(None);
    }
    let mut arguments = rest.split_whitespace();
    let command = arguments.next().ok_or(CommandError::InvalidArguments)?;
    if command.len() > 64 || arguments.next().is_some() {
        return Err(CommandError::InvalidArguments);
    }
    uuid::Uuid::parse_str(command)
        .map(hull_core::CommandId::from_uuid)
        .map(Some)
        .map_err(|_| CommandError::InvalidArguments)
}

/// Whether text names the reserved local saved-compaction discovery command.
///
/// This classifier deliberately accepts malformed arguments too, so the real CLI can route
/// them to local parsing without first initializing provider configuration.
#[must_use]
pub fn is_saved_compact_request(text: &str) -> bool {
    saved_compact_rest(text).is_some()
}

fn saved_compact_rest(text: &str) -> Option<&str> {
    let rest = text.trim_start().strip_prefix("/compact-saved")?;
    if rest.is_empty() || rest.starts_with(char::is_whitespace) {
        Some(rest)
    } else {
        None
    }
}

/// Parses `/compact-saved` or `/compact-saved after COMMAND_ID`.
///
/// # Errors
/// Rejects any other arguments instead of interpreting them as guidance or implicit retry.
pub fn parse_saved_compact_query(text: &str) -> Result<Option<SavedCompactQuery>, CommandError> {
    let Some(rest) = saved_compact_rest(text) else {
        return Ok(None);
    };
    let mut arguments = rest.split_whitespace();
    let after = match arguments.next() {
        None => None,
        Some("after") => {
            let id = arguments.next().ok_or(CommandError::InvalidArguments)?;
            if id.len() > 64 || arguments.next().is_some() {
                return Err(CommandError::InvalidArguments);
            }
            Some(hull_core::CommandId::from_uuid(
                uuid::Uuid::parse_str(id).map_err(|_| CommandError::InvalidArguments)?,
            ))
        }
        Some(_) => return Err(CommandError::InvalidArguments),
    };
    Ok(Some(SavedCompactQuery { after }))
}

fn skill_entry(skill: &SkillMetadata) -> CommandEntry {
    CommandEntry {
        name: skill.name.clone(),
        description: skill.description.clone(),
        source: Some(skill.source.clone()),
        kind: CommandKind::Skill,
        scope: Some(match skill.scope {
            SkillScope::Project => CommandScope::Project,
            SkillScope::User => CommandScope::User,
        }),
        shadowed_sources: skill.shadowed_sources.clone(),
    }
}

fn expand_arguments(body: &str, arguments: &[String]) -> Result<String, CommandError> {
    let mut expanded = String::with_capacity(body.len());
    let mut chars = body.char_indices().peekable();
    while let Some((_, character)) = chars.next() {
        if character != '$' {
            expanded.push(character);
            continue;
        }
        let Some(&(start, next)) = chars.peek() else {
            expanded.push('$');
            continue;
        };
        if next == 'A' && body[start..].starts_with("ARGUMENTS") {
            for _ in "ARGUMENTS".chars() {
                chars.next();
            }
            expanded.push_str(&arguments.join(" "));
        } else if next.is_ascii_digit() {
            let mut digits = String::new();
            while let Some((_, digit)) = chars.peek().copied() {
                if !digit.is_ascii_digit() {
                    break;
                }
                digits.push(digit);
                chars.next();
            }
            let index = digits
                .parse::<usize>()
                .map_err(|_| CommandError::InvalidArguments)?;
            if index == 0 {
                expanded.push('$');
                expanded.push_str(&digits);
            } else {
                let argument = arguments
                    .get(index - 1)
                    .ok_or(CommandError::InvalidArguments)?;
                expanded.push_str(argument);
            }
        } else {
            expanded.push('$');
        }
        if expanded.len() > MAX_CONTEXT_BYTES {
            return Err(CommandError::TooLarge);
        }
    }
    Ok(expanded)
}

fn discover_candidates(
    project_root: Option<&Path>,
    user_root: Option<&Path>,
    limits: CommandDiscoveryLimits,
    diagnostics: &mut Vec<CommandDiagnostic>,
) -> (Vec<Candidate>, bool) {
    let mut candidates = Vec::new();
    let mut truncated = false;
    for (scope, root) in [
        (CommandScope::Project, project_root),
        (CommandScope::User, user_root),
    ] {
        let Some(root) = root else { continue };
        for (folder_priority, folder) in [".agents/commands", ".claude/commands"]
            .into_iter()
            .enumerate()
        {
            let directory = root.join(folder);
            let source_label = format!(
                "{} {folder}",
                match scope {
                    CommandScope::Project => "project",
                    CommandScope::User => "user",
                }
            );
            if discover_directory(
                &directory,
                &source_label,
                scope,
                (usize::from(scope == CommandScope::User) * 2) + folder_priority,
                &mut candidates,
                diagnostics,
                limits,
            ) {
                truncated = true;
                break;
            }
        }
        if truncated {
            break;
        }
    }
    (candidates, truncated)
}

fn push_diagnostic(diagnostics: &mut Vec<CommandDiagnostic>, diagnostic: CommandDiagnostic) {
    if diagnostics.len() < MAX_COMMAND_DIAGNOSTICS - 1 {
        diagnostics.push(diagnostic);
    } else if diagnostics.len() == MAX_COMMAND_DIAGNOSTICS - 1 {
        if diagnostic.kind == CommandDiagnosticKind::IncompleteDiscovery {
            diagnostics.push(diagnostic);
        } else {
            diagnostics.push(CommandDiagnostic {
                source: diagnostic.source,
                message: "command diagnostic limit reached; additional details may include undiscovered commands".to_owned(),
                kind: CommandDiagnosticKind::IncompleteDiscovery,
            });
        }
    }
}

fn discover_directory(
    directory: &Path,
    source_label: &str,
    scope: CommandScope,
    priority: usize,
    candidates: &mut Vec<Candidate>,
    diagnostics: &mut Vec<CommandDiagnostic>,
    limits: CommandDiscoveryLimits,
) -> bool {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return false,
        Err(error) => {
            push_diagnostic(
                diagnostics,
                CommandDiagnostic {
                    source: directory.to_path_buf(),
                    message: format!("{source_label} command directory could not be read"),
                    kind: CommandDiagnosticKind::IncompleteDiscovery,
                },
            );
            // A path that is definitively a file cannot contain higher-priority commands, so
            // continue to later directories. Permission and other ambiguous failures must stop
            // lower-priority scanning to avoid letting an unseen command lose precedence.
            return error.kind() != std::io::ErrorKind::NotADirectory;
        }
    };
    let mut files = Vec::new();
    let mut had_entry_error = false;
    let mut entries = entries;
    for entry in entries.by_ref().take(limits.max_entries_per_directory) {
        match entry {
            Ok(entry) => files.push(entry.path()),
            Err(_) => had_entry_error = true,
        }
    }
    let reached_scan_limit = entries.next().is_some();
    if had_entry_error {
        push_diagnostic(
            diagnostics,
            CommandDiagnostic {
                source: directory.to_path_buf(),
                message: format!("one or more entries in {source_label} could not be read"),
                kind: CommandDiagnosticKind::IncompleteDiscovery,
            },
        );
    }
    if reached_scan_limit {
        push_diagnostic(
            diagnostics,
            CommandDiagnostic {
                source: directory.to_path_buf(),
                message: format!(
                    "{source_label} command discovery reached its {}-entry scan limit; lower-priority sources were skipped",
                    limits.max_entries_per_directory
                ),
                kind: CommandDiagnosticKind::IncompleteDiscovery,
            },
        );
    }
    files.sort();
    for path in &files {
        if add_command_candidate(
            path,
            source_label,
            scope,
            priority,
            candidates,
            diagnostics,
            limits.max_custom_commands,
        ) {
            return true;
        }
    }
    reached_scan_limit || had_entry_error
}

fn add_command_candidate(
    path: &Path,
    source_label: &str,
    scope: CommandScope,
    priority: usize,
    candidates: &mut Vec<Candidate>,
    diagnostics: &mut Vec<CommandDiagnostic>,
    max_custom_commands: usize,
) -> bool {
    if path.extension().is_none_or(|extension| extension != "md") {
        return false;
    }
    let Some(name) = path.file_stem().and_then(|name| name.to_str()) else {
        push_diagnostic(
            diagnostics,
            CommandDiagnostic {
                source: path.to_path_buf(),
                message: "command filename is not valid UTF-8".to_owned(),
                kind: CommandDiagnosticKind::Definition,
            },
        );
        return false;
    };
    if !valid_name(name) {
        push_diagnostic(
            diagnostics,
            CommandDiagnostic {
                source: path.to_path_buf(),
                message:
                    "command filename must use lowercase letters, digits, hyphens or underscores"
                        .to_owned(),
                kind: CommandDiagnosticKind::Definition,
            },
        );
        return false;
    }
    if candidates.len() >= max_custom_commands {
        push_diagnostic(
            diagnostics,
            CommandDiagnostic {
                source: path
                    .parent()
                    .unwrap_or_else(|| Path::new("."))
                    .to_path_buf(),
                message: format!(
                    "command discovery reached its {max_custom_commands}-command limit; additional commands may be missing and lower-priority sources were skipped"
                ),
                kind: CommandDiagnosticKind::IncompleteDiscovery,
            },
        );
        return true;
    }
    let description = command_description(path, source_label, diagnostics);
    candidates.push(Candidate {
        entry: CommandEntry {
            name: name.to_owned(),
            description,
            source: Some(path.to_path_buf()),
            kind: CommandKind::Custom,
            scope: Some(scope),
            shadowed_sources: Vec::new(),
        },
        priority,
    });
    false
}

fn command_description(
    path: &Path,
    source_label: &str,
    diagnostics: &mut Vec<CommandDiagnostic>,
) -> String {
    let fallback = String::new();
    let Ok(metadata) = fs::symlink_metadata(path) else {
        push_diagnostic(
            diagnostics,
            CommandDiagnostic {
                source: path.to_path_buf(),
                message: format!("command metadata in {source_label} could not be read"),
                kind: CommandDiagnosticKind::IncompleteDiscovery,
            },
        );
        return fallback;
    };
    if !metadata.file_type().is_file() {
        push_diagnostic(
            diagnostics,
            CommandDiagnostic {
                source: path.to_path_buf(),
                message: "command must be a regular file".to_owned(),
                kind: CommandDiagnosticKind::Definition,
            },
        );
        return fallback;
    }
    let Ok(file) = File::open(path) else {
        push_diagnostic(
            diagnostics,
            CommandDiagnostic {
                source: path.to_path_buf(),
                message: format!("command metadata in {source_label} could not be read"),
                kind: CommandDiagnosticKind::IncompleteDiscovery,
            },
        );
        return fallback;
    };
    let mut bytes = Vec::new();
    if file
        .take(MAX_COMMAND_METADATA_READ_BYTES)
        .read_to_end(&mut bytes)
        .is_err()
    {
        push_diagnostic(
            diagnostics,
            CommandDiagnostic {
                source: path.to_path_buf(),
                message: format!("command metadata in {source_label} could not be read"),
                kind: CommandDiagnosticKind::IncompleteDiscovery,
            },
        );
        return fallback;
    }
    let prefix_bytes = &bytes[..bytes.len().min(MAX_COMMAND_METADATA_BYTES)];
    let valid_prefix_len = match std::str::from_utf8(prefix_bytes) {
        Ok(_) => prefix_bytes.len(),
        Err(error) if error.error_len().is_none() => {
            let lookahead_proves_truncation = match std::str::from_utf8(&bytes) {
                Ok(_) => true,
                Err(lookahead_error) => lookahead_error.valid_up_to() >= MAX_COMMAND_METADATA_BYTES,
            };
            if lookahead_proves_truncation {
                error.valid_up_to()
            } else {
                push_diagnostic(
                    diagnostics,
                    CommandDiagnostic {
                        source: path.to_path_buf(),
                        message: format!("command metadata in {source_label} could not be read"),
                        kind: CommandDiagnosticKind::IncompleteDiscovery,
                    },
                );
                return fallback;
            }
        }
        Err(_) => {
            push_diagnostic(
                diagnostics,
                CommandDiagnostic {
                    source: path.to_path_buf(),
                    message: format!("command metadata in {source_label} could not be read"),
                    kind: CommandDiagnosticKind::IncompleteDiscovery,
                },
            );
            return fallback;
        }
    };
    let Ok(prefix) = std::str::from_utf8(&prefix_bytes[..valid_prefix_len]) else {
        return fallback;
    };
    parse_command_description(prefix, fallback)
}

fn parse_command_description(prefix: &str, fallback: String) -> String {
    let mut lines = prefix.lines();
    if lines.next().is_none_or(|line| line.trim() != "---") {
        return fallback;
    }
    let mut parsed_description = None;
    let mut closed = false;
    for line in lines {
        if line.trim() == "---" {
            closed = true;
            break;
        }
        if let Some(value) = line.strip_prefix("description:") {
            let value = value.trim().trim_matches(['"', '\'']);
            if !value.is_empty() {
                parsed_description = Some(value.chars().take(160).collect());
            }
        }
    }
    if closed {
        parsed_description.unwrap_or(fallback)
    } else {
        fallback
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
        })
}

fn parse_arguments(text: &str) -> Option<Vec<String>> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut escaped = false;
    let mut started = false;
    for character in text.chars() {
        if escaped {
            current.push(character);
            escaped = false;
            started = true;
            continue;
        }
        match (quote, character) {
            (_, '\\') => {
                escaped = true;
                started = true;
            }
            (Some(active), character) if active == character => quote = None,
            (Some(_), character) => current.push(character),
            (None, '\'' | '"') => {
                quote = Some(character);
                started = true;
            }
            (None, character) if character.is_whitespace() => {
                if started {
                    args.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            (None, character) => {
                current.push(character);
                started = true;
            }
        }
        if args.len() > MAX_ARGUMENTS || current.len() > MAX_ARGUMENT_BYTES {
            return None;
        }
    }
    if escaped || quote.is_some() {
        return None;
    }
    if started {
        args.push(current);
    }
    let total_bytes = args.iter().map(String::len).sum::<usize>();
    (args.len() <= MAX_ARGUMENTS && total_bytes <= MAX_ARGUMENT_BYTES).then_some(args)
}

fn read_bounded(path: &Path, limit: u64) -> Result<String, CommandError> {
    let metadata = fs::symlink_metadata(path).map_err(|_| CommandError::Read)?;
    if !metadata.file_type().is_file() || metadata.len() > limit {
        return Err(CommandError::TooLarge);
    }
    let file = File::open(path).map_err(|_| CommandError::Read)?;
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| CommandError::Read)?;
    if bytes.len() as u64 > limit {
        return Err(CommandError::TooLarge);
    }
    String::from_utf8(bytes).map_err(|_| CommandError::Read)
}

fn expand_context_files(body: &str, project_root: Option<&Path>) -> Result<String, CommandError> {
    let root = project_root
        .map(fs::canonicalize)
        .transpose()
        .map_err(|_| CommandError::ContextFile)?;
    let mut output = String::with_capacity(body.len());
    let mut pending = body;
    while let Some(start) = pending.find('@') {
        output.push_str(&pending[..start]);
        let after = &pending[start + 1..];
        let end = after
            .find(|character: char| {
                character.is_whitespace() || matches!(character, ')' | ']' | ',')
            })
            .unwrap_or(after.len());
        if end == 0 {
            output.push('@');
            pending = after;
            continue;
        }
        let root = root.as_deref().ok_or(CommandError::ContextFile)?;
        let mut reference_end = end;
        let canonical = loop {
            let candidate = root.join(&after[..reference_end]);
            if let Ok(canonical) = fs::canonicalize(&candidate)
                && canonical.starts_with(root)
                && canonical.is_file()
            {
                break canonical;
            }
            let Some(last) = after[..reference_end].chars().next_back() else {
                return Err(CommandError::ContextFile);
            };
            if !matches!(last, '.' | '!' | '?' | ':' | ';') {
                return Err(CommandError::ContextFile);
            }
            reference_end -= last.len_utf8();
        };
        let reference = &after[..reference_end];
        let opening = format!(
            "\n<context-file path={}>\n",
            serde_json::to_string(reference).map_err(|_| CommandError::ContextFile)?
        );
        let closing = "\n</context-file>\n";
        let remaining_body = &after[reference_end..];
        let reserved = output
            .len()
            .checked_add(opening.len())
            .and_then(|length| length.checked_add(closing.len()))
            .and_then(|length| length.checked_add(remaining_body.len()))
            .ok_or(CommandError::TooLarge)?;
        let remaining = MAX_CONTEXT_BYTES
            .checked_sub(reserved)
            .ok_or(CommandError::TooLarge)?;
        let remaining = u64::try_from(remaining).map_err(|_| CommandError::TooLarge)?;
        let contents = read_bounded(&canonical, remaining)?;
        output.push_str(&opening);
        output.push_str(&contents);
        output.push_str(closing);
        pending = remaining_body;
        if output.len().saturating_add(pending.len()) > MAX_CONTEXT_BYTES {
            return Err(CommandError::TooLarge);
        }
    }
    output.push_str(pending);
    if output.len() > MAX_CONTEXT_BYTES {
        return Err(CommandError::TooLarge);
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_command_preserves_free_form_guidance_without_matching_longer_names() {
        assert_eq!(
            parse_compact_command("  /compact Keep the migration choices and open blockers.\n")
                .unwrap(),
            Some(CompactCommand {
                what_to_keep: Some("Keep the migration choices and open blockers.".to_owned()),
            })
        );
        assert_eq!(
            parse_compact_command("/compact").unwrap(),
            Some(CompactCommand { what_to_keep: None })
        );
        assert_eq!(parse_compact_command("/compacted text").unwrap(), None);
        assert_eq!(parse_compact_command("ordinary message").unwrap(), None);
    }

    #[test]
    fn compact_command_rejects_oversized_guidance() {
        let input = format!("/compact {}", "x".repeat(MAX_ARGUMENT_BYTES + 1));
        assert_eq!(parse_compact_command(&input), Err(CommandError::TooLarge));
    }
    use crate::skills::SkillRegistry;

    fn write(root: &Path, relative: &str, body: &str) -> PathBuf {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, body).unwrap();
        path
    }

    #[test]
    fn builtins_then_custom_commands_then_skills_resolve_name_collisions() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        let user = temp.path().join("user");
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../missions/hull-v2/slices/01-skills-and-commands/fixtures");
        let project_fixture = fixture.join("project");
        let user_fixture = fixture.join("user");
        write(
            &project,
            ".agents/commands/review-diff.md",
            "Project command wins.",
        );
        write(
            &project,
            ".claude/commands/help.md",
            "Shadowed by built-in.",
        );
        write(
            &user,
            ".agents/commands/review-diff.md",
            "User command loses.",
        );
        let skills = SkillRegistry::discover(Some(&project_fixture), Some(&user_fixture));
        let registry = CommandRegistry::discover(Some(&project), Some(&user), &skills);

        let review = registry
            .entries()
            .iter()
            .find(|entry| entry.name == "review-diff")
            .unwrap();
        assert_eq!(review.kind, CommandKind::Custom);
        assert_eq!(
            review.source.as_deref(),
            Some(project.join(".agents/commands/review-diff.md").as_path())
        );
        assert!(
            review
                .shadowed_sources
                .iter()
                .any(|path| path.ends_with(".agents/skills/review-diff/SKILL.md"))
        );
        assert!(
            registry
                .diagnostics()
                .iter()
                .any(|diagnostic| diagnostic.message.contains("built-in"))
        );
        assert_eq!(
            registry
                .entries()
                .iter()
                .find(|entry| entry.name == "help")
                .unwrap()
                .kind,
            CommandKind::BuiltIn
        );

        let invocation = registry
            .parse("/review-diff inspect \"safe argument\"")
            .unwrap()
            .unwrap();
        assert_eq!(invocation.arguments, ["inspect", "safe argument"]);
        assert_eq!(
            registry.parse("/review-diffish no-match"),
            Err(CommandError::NotFound)
        );
    }

    #[test]
    fn command_directory_read_failure_is_reported_without_hiding_other_commands() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        write(&project, ".agents/commands", "not a directory");
        write(&project, ".claude/commands/visible.md", "visible command");

        let registry = CommandRegistry::discover(Some(&project), None, &SkillRegistry::default());

        assert!(
            registry
                .entries()
                .iter()
                .any(|entry| entry.name == "visible")
        );
        let incomplete = registry
            .diagnostics()
            .iter()
            .filter(|diagnostic| diagnostic.kind == CommandDiagnosticKind::IncompleteDiscovery)
            .collect::<Vec<_>>();
        assert_eq!(incomplete.len(), 1);
        assert_eq!(
            incomplete[0].message,
            "project .agents/commands command directory could not be read"
        );
        let warning = registry.incomplete_discovery_warning().unwrap();
        assert!(warning.contains("Some commands may be missing"));
        assert!(warning.contains("project .agents/commands"));
        assert!(!warning.contains(temp.path().to_string_lossy().as_ref()));
    }

    #[test]
    fn valid_multibyte_metadata_at_the_byte_limit_is_not_reported_as_unreadable() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        let commands = project.join(".agents/commands");
        fs::create_dir_all(&commands).unwrap();

        let mut content = b"---\ndescription: ".to_vec();
        content.resize(MAX_COMMAND_METADATA_BYTES - 1, b'a');
        content.extend_from_slice("é\n---\nbody".as_bytes());
        assert!(std::str::from_utf8(&content).is_ok());
        fs::write(commands.join("long-metadata.md"), content).unwrap();

        let registry = CommandRegistry::discover(Some(&project), None, &SkillRegistry::default());

        assert!(
            registry
                .entries()
                .iter()
                .any(|entry| entry.name == "long-metadata")
        );
        assert_eq!(registry.incomplete_discovery_warning(), None);
    }

    #[test]
    fn incomplete_utf8_at_eof_is_reported_even_at_metadata_cap() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        let commands = project.join(".agents/commands");
        fs::create_dir_all(&commands).unwrap();

        let short_invalid = b"---\ndescription: \xc3";
        fs::write(commands.join("short-invalid.md"), short_invalid).unwrap();

        let mut cap_invalid = b"---\ndescription: ".to_vec();
        cap_invalid.resize(MAX_COMMAND_METADATA_BYTES - 1, b'a');
        cap_invalid.push(0xc3);
        assert_eq!(cap_invalid.len(), MAX_COMMAND_METADATA_BYTES);
        fs::write(commands.join("cap-invalid.md"), cap_invalid).unwrap();

        let registry = CommandRegistry::discover(Some(&project), None, &SkillRegistry::default());
        let incomplete = registry
            .diagnostics()
            .iter()
            .filter(|diagnostic| diagnostic.kind == CommandDiagnosticKind::IncompleteDiscovery)
            .collect::<Vec<_>>();

        assert_eq!(incomplete.len(), 2);
        assert!(incomplete.iter().any(|diagnostic| {
            diagnostic
                .source
                .file_name()
                .is_some_and(|name| name == "short-invalid.md")
        }));
        assert!(incomplete.iter().any(|diagnostic| {
            diagnostic
                .source
                .file_name()
                .is_some_and(|name| name == "cap-invalid.md")
        }));
        let warning = registry.incomplete_discovery_warning().unwrap();
        assert!(warning.contains("project .agents/commands"));
        assert!(!warning.contains(temp.path().to_string_lossy().as_ref()));
    }

    #[test]
    fn command_discovery_includes_commands_beyond_the_previous_limit() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        let commands = project.join(".agents/commands");
        fs::create_dir_all(&commands).unwrap();
        for index in 0..400 {
            fs::write(commands.join(format!("command-{index:03}.md")), "command").unwrap();
        }

        let registry = CommandRegistry::discover(Some(&project), None, &SkillRegistry::default());
        let custom_count = registry
            .entries()
            .iter()
            .filter(|entry| entry.kind == CommandKind::Custom)
            .count();

        assert_eq!(custom_count, 400);
        assert_eq!(registry.incomplete_discovery_warning(), None);
        let invocation = registry.parse("/command-399").unwrap().unwrap();
        assert_eq!(invocation.entry.name, "command-399");
    }

    #[test]
    fn bounded_discovery_warns_and_skips_lower_priority_sources() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        let user = temp.path().join("user");
        write(&project, ".agents/commands/alpha.md", "Project alpha.");
        write(&project, ".agents/commands/beta.md", "Project beta.");
        write(&user, ".agents/commands/user-only.md", "User command.");

        let registry = CommandRegistry::discover_with_limits(
            Some(&project),
            Some(&user),
            &SkillRegistry::default(),
            CommandDiscoveryLimits {
                max_custom_commands: 1,
                max_entries_per_directory: 16,
            },
        );

        assert!(registry.entries().iter().any(|entry| entry.name == "alpha"));
        assert!(
            !registry
                .entries()
                .iter()
                .any(|entry| entry.name == "user-only")
        );
        assert!(registry.incomplete_discovery_warning().is_some());
        let invocation = registry.parse("/alpha").unwrap().unwrap();
        assert_eq!(invocation.entry.name, "alpha");
    }

    #[test]
    fn bounded_directory_scan_warns_when_entries_remain() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        write(&project, ".agents/commands/alpha.md", "Alpha.");
        write(&project, ".agents/commands/beta.md", "Beta.");

        let registry = CommandRegistry::discover_with_limits(
            Some(&project),
            None,
            &SkillRegistry::default(),
            CommandDiscoveryLimits {
                max_custom_commands: 16,
                max_entries_per_directory: 1,
            },
        );

        assert!(registry.incomplete_discovery_warning().is_some());
        assert!(registry.entries().len() <= BUILT_INS.len() + 1);
    }

    #[test]
    fn invalid_skill_metadata_does_not_claim_discovery_was_incomplete() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        write(
            &project,
            ".agents/skills/bad-name/SKILL.md",
            "---\nname: Bad Name\ndescription: Invalid shortcut.\n---\n",
        );

        let skills = SkillRegistry::discover(Some(&project), None);
        assert_eq!(
            skills.diagnostics()[0].kind,
            SkillDiagnosticKind::Definition
        );
        let registry = CommandRegistry::discover(Some(&project), None, &skills);

        assert!(registry.incomplete_discovery_warning().is_none());
        assert!(registry.diagnostics().iter().any(|diagnostic| {
            diagnostic.kind == CommandDiagnosticKind::Definition
                && diagnostic.message.contains("invalid name")
        }));
    }

    #[test]
    fn skills_beyond_the_former_registry_limit_do_not_report_incomplete_discovery() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        for index in 0..66 {
            let name = format!("skill-{index}");
            write(
                &project,
                &format!(".agents/skills/{name}/SKILL.md"),
                &format!("---\nname: {name}\ndescription: A small skill.\n---\nbody"),
            );
        }

        let skills = SkillRegistry::discover(Some(&project), None);
        let commands = CommandRegistry::discover(Some(&project), None, &skills);

        assert!(
            commands
                .entries()
                .iter()
                .any(|entry| entry.name == "skill-65")
        );
        assert_eq!(commands.incomplete_discovery_warning(), None);
        assert!(
            !commands
                .diagnostics()
                .iter()
                .any(|diagnostic| diagnostic.message.contains("skill registry limit"))
        );
    }

    #[test]
    fn custom_command_expands_arguments_and_checked_context_without_changing_original() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        let user = temp.path().join("user");
        let source = write(
            &project,
            ".agents/commands/triage.md",
            "Triage $1 for $2. Full request: $ARGUMENTS. Notes: @context.md. Again @context.md.",
        );
        write(&project, "context.md", "Only trusted project context.");
        let registry =
            CommandRegistry::discover(Some(&project), Some(&user), &SkillRegistry::default());
        let invocation = registry
            .parse("/triage \"login failure\" api original request")
            .unwrap()
            .unwrap();
        let expanded = registry.expand(&invocation, Some(&project)).unwrap();

        assert_eq!(
            expanded.original_message,
            "/triage \"login failure\" api original request"
        );
        assert_eq!(expanded.entry.source.as_deref(), Some(source.as_path()));
        assert!(
            expanded
                .instruction_layer
                .contains("Triage login failure for api.")
        );
        assert!(
            expanded
                .instruction_layer
                .contains("Full request: login failure api original request.")
        );
        assert!(
            expanded
                .instruction_layer
                .contains("Only trusted project context.")
        );
        assert_eq!(
            expanded
                .instruction_layer
                .matches("Only trusted project context.")
                .count(),
            2
        );
    }

    #[test]
    fn malformed_quotes_missing_arguments_and_escaping_context_files_fail_closed() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        let outside = temp.path().join("outside.md");
        let user = temp.path().join("user");
        let source = write(
            &project,
            ".agents/commands/triage.md",
            "Need $2 and @../outside.md",
        );
        fs::write(outside, "not allowed").unwrap();
        let registry =
            CommandRegistry::discover(Some(&project), Some(&user), &SkillRegistry::default());

        assert_eq!(
            registry.parse("/triage 'unterminated"),
            Err(CommandError::InvalidArguments)
        );
        let missing = registry.parse("/triage only-one").unwrap().unwrap();
        assert_eq!(
            registry.expand(&missing, Some(&project)),
            Err(CommandError::InvalidArguments)
        );
        write(
            &project,
            ".agents/commands/triage.md",
            "Read @../outside.md",
        );
        let refreshed =
            CommandRegistry::discover(Some(&project), Some(&user), &SkillRegistry::default());
        let invocation = refreshed.parse("/triage ok value").unwrap().unwrap();
        assert_eq!(
            refreshed.expand(&invocation, Some(&project)),
            Err(CommandError::ContextFile)
        );
        assert!(source.exists());
    }

    #[test]
    fn placeholder_expansion_is_single_pass_and_handles_multi_digit_positions() {
        let expanded = expand_arguments(
            "$1 $10 $ARGUMENTS $0",
            &(1..=10)
                .map(|value| format!("arg{value}"))
                .collect::<Vec<_>>(),
        )
        .unwrap();
        assert_eq!(
            expanded,
            "arg1 arg10 arg1 arg2 arg3 arg4 arg5 arg6 arg7 arg8 arg9 arg10 $0"
        );

        let injected = expand_arguments("$1 then literal", &["$2".to_owned()]).unwrap();
        assert_eq!(injected, "$2 then literal");
    }

    #[test]
    fn skill_shortcut_loads_its_body_from_the_shared_skill_registry() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../missions/hull-v2/slices/01-skills-and-commands/fixtures");
        let project = fixtures.join("project");
        let user = fixtures.join("user");
        let skills = SkillRegistry::discover(Some(&project), Some(&user));
        let registry = CommandRegistry::discover(Some(&project), Some(&user), &skills);
        let invocation = registry
            .parse("/plan-small-task improve logs")
            .unwrap()
            .unwrap();
        assert_eq!(invocation.entry.kind, CommandKind::Skill);
        let expanded = registry.expand(&invocation, Some(&project)).unwrap();
        assert!(
            expanded
                .instruction_layer
                .contains("<hull-command name=\"/plan-small-task\"")
        );
        assert!(
            expanded
                .instruction_layer
                .contains("Given a task with a clear outcome")
        );
        assert_eq!(expanded.original_message, "/plan-small-task improve logs");
    }

    #[test]
    fn command_discovery_reads_only_bounded_description_metadata() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        let user = temp.path().join("user");
        let command = project.join(".agents/commands/inspect.md");
        fs::create_dir_all(command.parent().unwrap()).unwrap();
        let mut contents =
            String::from("---\ndescription: Inspect focused evidence\n---\nDo detailed work.\n");
        contents.push_str(&"x".repeat(usize::try_from(MAX_COMMAND_BYTES).unwrap()));
        fs::write(&command, contents).unwrap();

        let registry =
            CommandRegistry::discover(Some(&project), Some(&user), &SkillRegistry::default());
        let entry = registry
            .entries()
            .iter()
            .find(|entry| entry.name == "inspect")
            .unwrap();
        assert_eq!(entry.description, "Inspect focused evidence");
        let invocation = registry.parse("/inspect").unwrap().unwrap();
        assert_eq!(
            registry.expand(&invocation, Some(&project)),
            Err(CommandError::TooLarge)
        );
    }

    #[test]
    fn command_without_description_has_no_redundant_name_fallback() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        let user = temp.path().join("user");
        write(
            &project,
            ".agents/commands/review-diff.md",
            "Review the current diff.",
        );

        let registry =
            CommandRegistry::discover(Some(&project), Some(&user), &SkillRegistry::default());
        let entry = registry
            .entries()
            .iter()
            .find(|entry| entry.name == "review-diff")
            .unwrap();

        assert_eq!(entry.description, "");
    }
}
