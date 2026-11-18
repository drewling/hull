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

use crate::skills::{SkillDiagnosticKind, SkillRegistry, SkillScope};
use thiserror::Error;

mod context_files;
mod runtime;

const MAX_DIRECTORY_ENTRIES: usize = 4_096;

const BUILT_INS: &[(&str, &str)] = &[
    (
        "clear",
        "Clear the current conversation context without deleting saved history",
    ),
    ("compact", "Compact the current conversation"),
    ("help", "Show available commands and shortcuts"),
    (
        "init",
        "Preview project instructions without overwriting files",
    ),
    ("model", "Choose the model for the current work"),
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

#[derive(Debug, Error, Eq, PartialEq)]
pub enum CommandError {
    #[error("command is not available")]
    NotFound,
    #[error("built-in command is not a prompt template")]
    BuiltIn,
    #[error("command arguments are malformed")]
    InvalidArguments,
    #[error("command arguments are malformed")]
    MissingArgument(usize),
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

fn merge_skill_entries(
    skills: &SkillRegistry,
    chosen: &mut BTreeMap<String, CommandEntry>,
    diagnostics: &mut Vec<CommandDiagnostic>,
) {
    for skill in skills.entries() {
        let name = skill.name.clone();
        let skill_entry = CommandEntry {
            name: name.clone(),
            description: skill.description.clone(),
            source: Some(skill.source.clone()),
            kind: CommandKind::Skill,
            scope: match skill.scope {
                SkillScope::BuiltIn => None,
                SkillScope::Project => Some(CommandScope::Project),
                SkillScope::User => Some(CommandScope::User),
            },
            shadowed_sources: skill.shadowed_sources.clone(),
        };
        if let Some(winner) = chosen.get_mut(&name) {
            if let Some(source) = skill_entry.source {
                winner.shadowed_sources.push(source.clone());
                push_diagnostic(
                    diagnostics,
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
        let mut diagnostics = Vec::new();
        let (mut candidates, discovery_truncated) =
            discover_candidates(project_root, user_root, &mut diagnostics);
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
            merge_skill_entries(skills, &mut chosen, &mut diagnostics);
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

    /// Return the registered command matched by a slash-prefixed message, even if its arguments
    /// are malformed.
    #[must_use]
    pub fn matching_entry(&self, original_message: &str) -> Option<&CommandEntry> {
        self.matching_entry_and_rest(original_message.trim_start())
            .map(|(entry, _)| entry)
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
        let Some((entry, rest)) = self.matching_entry_and_rest(text) else {
            return Err(CommandError::NotFound);
        };
        Ok(Some(CommandInvocation {
            entry: entry.clone(),
            arguments: parse_arguments(rest).ok_or(CommandError::InvalidArguments)?,
            original_message: original_message.to_owned(),
        }))
    }

    /// Expands a registered prompt command while leaving ordinary text unmodified.
    ///
    /// # Errors
    /// Returns [`CommandError::NotFound`] for unknown slash commands, [`CommandError::BuiltIn`]
    /// for built-in commands, or the parsing or expansion error for a registered prompt.
    pub fn expand_message(
        &self,
        original_message: &str,
    ) -> Result<Option<ExpandedCommand>, CommandError> {
        let invocation = match self.parse(original_message) {
            Ok(Some(invocation)) => invocation,
            Ok(None) => return Ok(None),
            Err(error) => return Err(error),
        };
        if invocation.entry.kind == CommandKind::BuiltIn {
            return Err(CommandError::BuiltIn);
        }
        self.expand(&invocation, self.project_root()).map(Some)
    }

    fn matching_entry_and_rest<'registry, 'text>(
        &'registry self,
        text: &'text str,
    ) -> Option<(&'registry CommandEntry, &'text str)> {
        self.entries
            .iter()
            .filter_map(|entry| {
                let rest = text.strip_prefix('/')?.strip_prefix(&entry.name)?;
                if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
                    return None;
                }
                Some((entry, rest.trim_start()))
            })
            .max_by_key(|(entry, _)| entry.name.len())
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
                read_project_file(&canonical_source)?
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
        let expanded = context_files::expand_context_files(&expanded, project_root)?;
        let source_path = if invocation.entry.kind == CommandKind::Skill {
            let path = source.and_then(Path::to_str).ok_or(CommandError::Changed)?;
            format!(
                " path={}",
                serde_json::to_string(path).map_err(|_| CommandError::Changed)?
            )
        } else {
            String::new()
        };
        Ok(ExpandedCommand {
            entry: invocation.entry.clone(),
            original_message: invocation.original_message.clone(),
            instruction_layer: format!(
                "<hull-command name=\"/{}\" source=\"{}\"{}>\n{}\n</hull-command>",
                invocation.entry.name,
                match invocation.entry.scope {
                    Some(CommandScope::Project) => "project",
                    Some(CommandScope::User) => "user",
                    None => "built-in",
                },
                source_path,
                expanded.trim()
            ),
        })
    }
}

/// Recognize the built-in `/compact` command without interpreting its free-form guidance as a
/// prompt or as shell syntax.
#[must_use]
pub fn parse_compact_command(text: &str) -> Option<CompactCommand> {
    let rest = text.trim_start().strip_prefix("/compact")?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let guidance = rest.trim();
    Some(CompactCommand {
        what_to_keep: (!guidance.is_empty()).then(|| guidance.to_owned()),
    })
}

/// Recognize the built-in `/clear` command, which takes no arguments.
///
/// # Errors
/// Returns [`CommandError::InvalidArguments`] when `/clear` is followed by arguments.
pub fn parse_clear_command(text: &str) -> Result<bool, CommandError> {
    let text = text.trim();
    if text == "/clear" {
        return Ok(true);
    }
    if text
        .strip_prefix("/clear")
        .is_some_and(|rest| rest.starts_with(char::is_whitespace))
    {
        return Err(CommandError::InvalidArguments);
    }
    Ok(false)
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
                    .ok_or(CommandError::MissingArgument(index))?;
                expanded.push_str(argument);
            }
        } else {
            expanded.push('$');
        }
    }
    Ok(expanded)
}

fn discover_candidates(
    project_root: Option<&Path>,
    user_root: Option<&Path>,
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
    diagnostics.push(diagnostic);
}

fn discover_directory(
    directory: &Path,
    source_label: &str,
    scope: CommandScope,
    priority: usize,
    candidates: &mut Vec<Candidate>,
    diagnostics: &mut Vec<CommandDiagnostic>,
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
    for entry in entries.by_ref().take(MAX_DIRECTORY_ENTRIES) {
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
                    "{source_label} command discovery reached its {MAX_DIRECTORY_ENTRIES}-entry scan limit; lower-priority sources were skipped"
                ),
                kind: CommandDiagnosticKind::IncompleteDiscovery,
            },
        );
    }
    files.sort();
    for path in &files {
        add_command_candidate(path, source_label, scope, priority, candidates, diagnostics);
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
) {
    if path.extension().is_none_or(|extension| extension != "md") {
        return;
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
        return;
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
        return;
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
    let Ok(mut file) = File::open(path) else {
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
    let mut text = String::new();
    if file.read_to_string(&mut text).is_err() {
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
    parse_command_description(&text, fallback, path, diagnostics)
}

fn parse_command_description(
    text: &str,
    fallback: String,
    path: &Path,
    diagnostics: &mut Vec<CommandDiagnostic>,
) -> String {
    let mut lines = text.lines();
    if lines.next().is_none_or(|line| line.trim() != "---") {
        return fallback;
    }
    let mut parsed_description = None;
    let mut has_description_field = false;
    let mut closed = false;
    for line in lines {
        if line.trim() == "---" {
            closed = true;
            break;
        }
        if let Some(value) = line.strip_prefix("description:") {
            has_description_field = true;
            let value = value.trim().trim_matches(['"', '\'']);
            if !value.is_empty() {
                parsed_description = Some(value.chars().take(160).collect());
            }
        }
    }
    if closed {
        return parsed_description.unwrap_or(fallback);
    }
    if has_description_field {
        push_diagnostic(
            diagnostics,
            CommandDiagnostic {
                source: path.to_path_buf(),
                message: "command frontmatter has an opening delimiter without a closing delimiter"
                    .to_owned(),
                kind: CommandDiagnosticKind::Definition,
            },
        );
    }
    fallback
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
    }
    if escaped || quote.is_some() {
        return None;
    }
    if started {
        args.push(current);
    }
    Some(args)
}

fn read_project_file(path: &Path) -> Result<String, CommandError> {
    let limit = crate::MAX_PROJECT_FILE_BYTES as u64;
    let metadata = fs::symlink_metadata(path).map_err(|_| CommandError::Read)?;
    if !metadata.file_type().is_file() || metadata.len() > limit {
        return Err(CommandError::TooLarge);
    }
    fs::read_to_string(path).map_err(|_| CommandError::Read)
}

#[cfg(test)]
mod tests;
