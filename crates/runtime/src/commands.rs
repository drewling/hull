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

use crate::skills::{
    SkillDiagnosticKind, SkillRegistry, SkillScope, project_folders, split_frontmatter,
};
use thiserror::Error;

mod context_files;
mod runtime;

const MAX_DIRECTORY_ENTRIES: usize = 4_096;

/// File mentions start a word, keeping ordinary `@` text such as email addresses literal.
#[must_use]
pub fn is_file_mention_start(text: &str, at: usize) -> bool {
    text.get(..at)
        .and_then(|before| before.chars().next_back())
        .is_none_or(char::is_whitespace)
}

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

impl ExpandedCommand {
    /// The finished user message: the instruction layer ahead of what the person typed, then their
    /// attachments in order, with the typed text as its display text.
    #[must_use]
    pub fn into_message(
        self,
        id: hull_core::MessageId,
        attachments: Vec<hull_core::ContentBlock>,
    ) -> hull_core::Message {
        let mut content = vec![
            hull_core::ContentBlock::Text {
                text: self.instruction_layer,
            },
            hull_core::ContentBlock::Text {
                text: self.original_message.clone(),
            },
        ];
        content.extend(attachments);
        hull_core::Message::new(id, hull_core::Role::User, content)
            .with_display_text(self.original_message)
    }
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
    #[error(
        "built-in commands cannot be sent with attachments; remove the files or send the command alone"
    )]
    BuiltInWithAttachments,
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
        diagnostics.push(CommandDiagnostic {
            source: diagnostic.source.clone(),
            message: format!("skill shortcut: {}", diagnostic.message),
            kind: match diagnostic.kind {
                SkillDiagnosticKind::Definition => CommandDiagnosticKind::Definition,
                SkillDiagnosticKind::IncompleteDiscovery => {
                    CommandDiagnosticKind::IncompleteDiscovery
                }
            },
        });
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
                diagnostics.push(CommandDiagnostic {
                    source,
                    message: format!(
                        "skill shortcut `/{name}` is shadowed by a higher-priority command"
                    ),
                    kind: CommandDiagnosticKind::Definition,
                });
            }
        } else {
            chosen.insert(name, skill_entry);
        }
    }
}

impl CommandRegistry {
    /// Discover prompt commands in precedence order and combine them with built-ins and skills.
    ///
    /// A project `.agents` command wins over project `.claude`, followed by the same in each of the
    /// project's repositories, then user `.agents` and user `.claude`. Built-ins always win over
    /// custom commands, and custom commands win over skill shortcuts. Losing paths remain on the winning entry for palette diagnostics.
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
                if let Some(source) = candidate.entry.source {
                    winner.shadowed_sources.push(source.clone());
                    let message = if winner.kind == CommandKind::BuiltIn {
                        format!("custom command `/{name}` is shadowed by a built-in")
                    } else {
                        format!(
                            "duplicate command `/{name}` is shadowed by a higher-priority source"
                        )
                    };
                    diagnostics.push(CommandDiagnostic {
                        source,
                        message,
                        kind: CommandDiagnosticKind::Definition,
                    });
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
    /// Returns [`CommandError::NotFound`] for an unknown slash command.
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
            arguments: split_arguments(rest),
            original_message: original_message.to_owned(),
        }))
    }

    /// Chat leaves unknown slash words and text-only built-ins to the normal send path.
    ///
    /// # Errors
    /// Rejects built-ins with attachments and propagates prompt expansion errors.
    pub fn expand_for_chat(
        &self,
        text: &str,
        has_attachments: bool,
    ) -> Result<Option<ExpandedCommand>, CommandError> {
        match self.expand_message(text) {
            Err(CommandError::BuiltIn) if has_attachments => {
                Err(CommandError::BuiltInWithAttachments)
            }
            Err(CommandError::BuiltIn | CommandError::NotFound) => Ok(None),
            result => result,
        }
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
        let Some(invocation) = self.parse(original_message)? else {
            return Ok(None);
        };
        match invocation.entry.kind {
            CommandKind::BuiltIn => Err(CommandError::BuiltIn),
            CommandKind::Skill => self.expand_user_only_skill(&invocation),
            CommandKind::Custom => self.expand(&invocation, self.project_root()).map(Some),
        }
    }

    /// The model loads a skill through the skill tool, so the message stays as typed. A skill
    /// with `disable-model-invocation` is the user's alone to run, so typing it expands it here.
    fn expand_user_only_skill(
        &self,
        invocation: &CommandInvocation,
    ) -> Result<Option<ExpandedCommand>, CommandError> {
        let name = &invocation.entry.name;
        if !self
            .skills
            .entries()
            .iter()
            .any(|skill| &skill.name == name && skill.disable_model_invocation)
        {
            return Ok(None);
        }
        let skill = self.skills.load(name).map_err(|_| CommandError::Changed)?;
        let body = skill.expanded(typed_arguments(invocation), self.project_root());
        Ok(Some(labeled_layer(invocation, &body)))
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

    /// Expand a custom command into a labeled instruction layer. Built-ins and skills never
    /// reach here: [`Self::expand_message`] handles them.
    ///
    /// # Errors
    /// Returns a [`CommandError`] when command content changed, arguments are missing, or a
    /// referenced project file is unavailable or unsafe.
    fn expand(
        &self,
        invocation: &CommandInvocation,
        project_root: Option<&Path>,
    ) -> Result<ExpandedCommand, CommandError> {
        let source = invocation.entry.source.as_deref();
        let content = {
            let source = source.ok_or(CommandError::Changed)?;
            let command_root = source.parent().ok_or(CommandError::Changed)?;
            let canonical_root =
                fs::canonicalize(command_root).map_err(|_| CommandError::Changed)?;
            let canonical_source = fs::canonicalize(source).map_err(|_| CommandError::Read)?;
            if !canonical_source.starts_with(&canonical_root) || !canonical_source.is_file() {
                return Err(CommandError::Changed);
            }
            read_project_file(&canonical_source)?
        };
        let body = split_frontmatter(&content).map_or(content.as_str(), |(_, body)| body);
        let typed = typed_arguments(invocation);
        let (body, used) = fill_arguments(body, typed);
        // Only the command's own text names files: an `@word` typed after it is just a word.
        let expanded = context_files::expand_context_files(&body, project_root)?;
        Ok(labeled_layer(
            invocation,
            &append_unused_arguments(expanded, used, typed),
        ))
    }
}

/// Everything typed after the command's name.
fn typed_arguments(invocation: &CommandInvocation) -> &str {
    invocation
        .original_message
        .trim_start()
        .strip_prefix('/')
        .and_then(|text| text.strip_prefix(&invocation.entry.name))
        .map_or("", str::trim)
}

fn labeled_layer(invocation: &CommandInvocation, body: &str) -> ExpandedCommand {
    ExpandedCommand {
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
            body.trim()
        ),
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

/// Claude Code's placeholders: `$ARGUMENTS` is what was typed, `$0`, `$1`, … and
/// `$ARGUMENTS[0]`, … are its words counted from zero, and `\$` keeps one literal. A placeholder
/// with no word stays as written; arguments that nothing takes follow the body.
pub(crate) fn expand_arguments(body: &str, typed: &str) -> String {
    let (expanded, used) = fill_arguments(body, typed);
    append_unused_arguments(expanded, used, typed)
}

fn append_unused_arguments(body: String, used: bool, typed: &str) -> String {
    if used || typed.is_empty() {
        body
    } else {
        format!("{}\n\nARGUMENTS: {typed}", body.trim_end())
    }
}

/// The body with its placeholders filled, and whether any took what was typed.
fn fill_arguments(body: &str, typed: &str) -> (String, bool) {
    let words = split_arguments(typed);
    let mut expanded = String::with_capacity(body.len());
    let mut used = false;
    let mut rest = body;
    while let Some((before, after)) = rest.split_once('$') {
        let digits = |text: &str| text.bytes().take_while(u8::is_ascii_digit).count();
        // The token's length after `$`, and which word it names; `None` is all of them.
        let token = if let Some(tail) = after.strip_prefix("ARGUMENTS") {
            let index = tail
                .strip_prefix('[')
                .and_then(|tail| tail.split_once(']'))
                .filter(|(index, _)| !index.is_empty() && digits(index) == index.len());
            Some(index.map_or(("ARGUMENTS".len(), None), |(index, _)| {
                ("ARGUMENTS[]".len() + index.len(), Some(index))
            }))
        } else {
            let length = digits(after);
            (length > 0).then(|| (length, Some(&after[..length])))
        };
        let Some((length, index)) = token else {
            expanded.push_str(before);
            expanded.push('$');
            rest = after;
            continue;
        };
        rest = &after[length..];
        if let Some(before) = before.strip_suffix('\\')
            && !before.ends_with('\\')
        {
            expanded.push_str(before);
            expanded.push('$');
            expanded.push_str(&after[..length]);
            continue;
        }
        expanded.push_str(before);
        let value = match index {
            None => Some(typed),
            Some(index) => index
                .parse::<usize>()
                .ok()
                .and_then(|index| words.get(index))
                .map(String::as_str),
        };
        if let Some(value) = value {
            used = true;
            expanded.push_str(value);
        } else {
            expanded.push('$');
            expanded.push_str(&after[..length]);
        }
    }
    expanded.push_str(rest);
    (expanded, used)
}

fn discover_candidates(
    project_root: Option<&Path>,
    user_root: Option<&Path>,
    diagnostics: &mut Vec<CommandDiagnostic>,
) -> (Vec<Candidate>, bool) {
    let mut candidates = Vec::new();
    let mut truncated = false;
    let mut remaining_entries = MAX_DIRECTORY_ENTRIES;
    let mut priority = 0;
    'roots: for (scope, root) in [
        (CommandScope::Project, project_root),
        (CommandScope::User, user_root),
    ] {
        let Some(root) = root else { continue };
        let folders = match scope {
            CommandScope::Project => project_folders(root),
            CommandScope::User => vec![root.to_path_buf()],
        };
        for directory in folders.iter().flat_map(|folder| {
            [".agents/commands", ".claude/commands"].map(|relative| folder.join(relative))
        }) {
            let source_label = format!(
                "{} {}",
                match scope {
                    CommandScope::Project => "project",
                    CommandScope::User => "user",
                },
                directory.strip_prefix(root).unwrap_or(&directory).display()
            );
            if discover_directory(
                (&directory, ""),
                &source_label,
                scope,
                priority,
                &mut remaining_entries,
                &mut candidates,
                diagnostics,
            ) {
                truncated = true;
                break 'roots;
            }
            priority += 1;
        }
    }
    (candidates, truncated)
}

/// `prefix` namespaces a subfolder's commands: `frontend/component.md` is `/frontend:component`.
fn discover_directory(
    (directory, prefix): (&Path, &str),
    source_label: &str,
    scope: CommandScope,
    priority: usize,
    remaining_entries: &mut usize,
    candidates: &mut Vec<Candidate>,
    diagnostics: &mut Vec<CommandDiagnostic>,
) -> bool {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return false,
        Err(error) => {
            diagnostics.push(CommandDiagnostic {
                source: directory.to_path_buf(),
                message: format!("{source_label} command directory could not be read"),
                kind: CommandDiagnosticKind::IncompleteDiscovery,
            });
            // A path that is definitively a file cannot contain higher-priority commands, so
            // continue to later directories. Permission and other ambiguous failures must stop
            // lower-priority scanning to avoid letting an unseen command lose precedence.
            return error.kind() != std::io::ErrorKind::NotADirectory;
        }
    };
    let mut files = Vec::new();
    let mut had_entry_error = false;
    let mut entries = entries;
    for entry in entries.by_ref().take(*remaining_entries) {
        *remaining_entries -= 1;
        match entry {
            Ok(entry) => files.push(entry.path()),
            Err(_) => had_entry_error = true,
        }
    }
    let reached_scan_limit = entries.next().is_some();
    if had_entry_error {
        diagnostics.push(CommandDiagnostic {
            source: directory.to_path_buf(),
            message: format!("one or more entries in {source_label} could not be read"),
            kind: CommandDiagnosticKind::IncompleteDiscovery,
        });
    }
    if reached_scan_limit {
        diagnostics.push(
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
    let mut truncated = reached_scan_limit || had_entry_error;
    for path in &files {
        let Ok(kind) = fs::symlink_metadata(path) else {
            continue;
        };
        // Linked folders are not followed, so the walk cannot loop.
        if kind.is_dir()
            && let Some(folder) = path.file_name().and_then(|name| name.to_str())
        {
            truncated |= discover_directory(
                (path, &format!("{prefix}{folder}:")),
                source_label,
                scope,
                priority,
                remaining_entries,
                candidates,
                diagnostics,
            );
        } else if kind.is_symlink() && path.is_dir() {
            diagnostics.push(CommandDiagnostic {
                source: path.clone(),
                message: "linked command folders are not read".to_owned(),
                kind: CommandDiagnosticKind::Definition,
            });
        } else {
            add_command_candidate(
                (path, prefix),
                source_label,
                scope,
                priority,
                candidates,
                diagnostics,
            );
        }
    }
    truncated
}

fn add_command_candidate(
    (path, prefix): (&Path, &str),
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
        diagnostics.push(CommandDiagnostic {
            source: path.to_path_buf(),
            message: "command filename is not valid UTF-8".to_owned(),
            kind: CommandDiagnosticKind::Definition,
        });
        return;
    };
    let name = format!("{prefix}{name}");
    if !name.split(':').all(valid_name) {
        diagnostics.push(CommandDiagnostic {
            source: path.to_path_buf(),
            message: "command filename must use lowercase letters, digits, hyphens or underscores"
                .to_owned(),
            kind: CommandDiagnosticKind::Definition,
        });
        return;
    }
    let description = command_description(path, source_label, diagnostics);
    candidates.push(Candidate {
        entry: CommandEntry {
            name,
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
        diagnostics.push(CommandDiagnostic {
            source: path.to_path_buf(),
            message: format!("command metadata in {source_label} could not be read"),
            kind: CommandDiagnosticKind::IncompleteDiscovery,
        });
        return fallback;
    };
    if !metadata.file_type().is_file() {
        diagnostics.push(CommandDiagnostic {
            source: path.to_path_buf(),
            message: "command must be a regular file".to_owned(),
            kind: CommandDiagnosticKind::Definition,
        });
        return fallback;
    }
    let Ok(mut file) = File::open(path) else {
        diagnostics.push(CommandDiagnostic {
            source: path.to_path_buf(),
            message: format!("command metadata in {source_label} could not be read"),
            kind: CommandDiagnosticKind::IncompleteDiscovery,
        });
        return fallback;
    };
    let mut text = String::new();
    if file.read_to_string(&mut text).is_err() {
        diagnostics.push(CommandDiagnostic {
            source: path.to_path_buf(),
            message: format!("command metadata in {source_label} could not be read"),
            kind: CommandDiagnosticKind::IncompleteDiscovery,
        });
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
        diagnostics.push(CommandDiagnostic {
            source: path.to_path_buf(),
            message: "command frontmatter has an opening delimiter without a closing delimiter"
                .to_owned(),
            kind: CommandDiagnosticKind::Definition,
        });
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

/// Shell-style words, so quotes keep spaces together. A stray quote, as in "don't", is just text.
fn split_arguments(text: &str) -> Vec<String> {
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
        return text.split_whitespace().map(str::to_owned).collect();
    }
    if started {
        args.push(current);
    }
    args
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
