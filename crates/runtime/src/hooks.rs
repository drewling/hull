use crate::bounded_process::ProcessOutput;
use hull_core::{ContentBlock, ToolOutcome};

pub(crate) struct HookResult {
    pub(crate) outcome: ToolOutcome,
    pub(crate) output: Option<ProcessOutput>,
}

impl HookResult {
    /// The hook's output when it exited with status 2, the Claude Code blocking status.
    fn blocked(&self) -> Option<&ProcessOutput> {
        self.output
            .as_ref()
            .filter(|output| output.exit_code == Some(2))
    }
}

use serde_json::Value;
use std::{
    collections::{HashMap, hash_map::Entry},
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

pub(crate) const DEFAULT_HOOK_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_HOOK_TIMEOUT_SECONDS: u64 = 24 * 60 * 60;

/// Declared in the order Settings lists events.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum HookEvent {
    SessionStart,
    UserPromptSubmit,
    PreToolUse,
    PostToolUse,
    PreCompact,
    Stop,
}

impl HookEvent {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SessionStart => "SessionStart",
            Self::UserPromptSubmit => "UserPromptSubmit",
            Self::PreToolUse => "PreToolUse",
            Self::PostToolUse => "PostToolUse",
            Self::PreCompact => "PreCompact",
            Self::Stop => "Stop",
        }
    }

    /// The values a matcher is tested against, or None when it is any tool name. Events without
    /// a subject are tested against "", so only a bare `*` matches them.
    fn subjects(self) -> Option<&'static [&'static str]> {
        match self {
            Self::PreToolUse | Self::PostToolUse => None,
            Self::SessionStart => Some(&["startup", "resume"]),
            Self::PreCompact => Some(&["auto"]),
            Self::UserPromptSubmit | Self::Stop => Some(&[""]),
        }
    }

    /// Whether `matcher` can select anything for this event: an exact value or a trailing `*`
    /// prefix, as for tool names.
    fn accepts_matcher(self, matcher: &str) -> bool {
        self.subjects().is_none_or(|subjects| {
            subjects
                .iter()
                .any(|subject| crate::tools::matches_name(matcher, subject))
        })
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "SessionStart" => Some(Self::SessionStart),
            "UserPromptSubmit" => Some(Self::UserPromptSubmit),
            "PreToolUse" => Some(Self::PreToolUse),
            "PostToolUse" => Some(Self::PostToolUse),
            "PreCompact" => Some(Self::PreCompact),
            "Stop" => Some(Self::Stop),
            _ => None,
        }
    }
}

/// A file Hull reads hooks from, in load order: user files first, then the project's.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum HookSource {
    /// `hooks.json` in Hull's data folder.
    UserHooks,
    /// `~/.claude/settings.json`.
    UserClaudeSettings,
    /// `hooks.json` in the project folder.
    ProjectHooks,
    /// `.claude/settings.json` in the project folder.
    ProjectClaudeSettings,
}

impl std::fmt::Display for HookSource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::UserHooks => "user hooks.json",
            Self::UserClaudeSettings => "user .claude/settings.json",
            Self::ProjectHooks => "project hooks.json",
            Self::ProjectClaudeSettings => "project .claude/settings.json",
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HookHandler {
    pub event: HookEvent,
    pub matcher: Option<String>,
    pub command: String,
    pub source: HookSource,
    pub(crate) order: usize,
    pub timeout: Duration,
    /// Later files that held the same event, matcher and command; only this handler runs.
    pub skipped_duplicates: Vec<HookSource>,
}

impl HookHandler {
    /// Whether this handler runs for `event` with `subject`: a tool name, a session source or a
    /// compaction trigger, and None for events without one.
    pub(crate) fn matches(&self, event: HookEvent, subject: Option<&str>) -> bool {
        self.event == event
            && self.matcher.as_deref().is_none_or(|matcher| {
                crate::tools::matches_name(matcher, subject.unwrap_or_default())
            })
    }
}

/// Why a hook file, or an entry in it, was not loaded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HookIssue {
    Unreadable,
    InvalidJson,
    NoHooksObject,
    /// A matcher group selects nothing Hull sends for its event, such as a regular expression or
    /// a Claude Code-only value. Shown in Settings only, since settings files are shared.
    UnsupportedMatcher,
    /// One entry was ignored; the text says which and why.
    Entry(&'static str),
}

impl HookIssue {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::Unreadable => "could not read hook configuration",
            Self::InvalidJson => "hook configuration is not valid JSON",
            Self::NoHooksObject => "hook configuration must contain a hooks object",
            Self::UnsupportedMatcher => "unsupported matcher for hook event",
            Self::Entry(message) => message,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HookDiagnostic {
    pub source: HookSource,
    pub issue: HookIssue,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct HookConfig {
    pub(crate) handlers: Vec<HookHandler>,
    pub(crate) diagnostics: Vec<HookDiagnostic>,
}

/// One file Hull reads hooks from for a project, and whether it exists now.
#[derive(Clone, Debug)]
pub struct HookFile {
    pub source: HookSource,
    pub path: PathBuf,
    pub exists: bool,
}

/// The hooks Hull would load for a project's next run, as Settings shows them.
#[derive(Clone, Debug)]
pub struct ProjectHooks {
    pub files: Vec<HookFile>,
    pub handlers: Vec<HookHandler>,
    pub diagnostics: Vec<HookDiagnostic>,
}

#[derive(Clone, Debug)]
pub(crate) struct HookConfigPaths {
    pub(crate) user_data_dir: PathBuf,
    pub(crate) user_root: Option<PathBuf>,
    pub(crate) scope: HookScope,
}

#[derive(Clone, Debug)]
pub(crate) enum HookScope {
    Host { cwd: PathBuf },
    Project { root: PathBuf },
}

impl HookConfigPaths {
    pub(crate) fn cwd(&self) -> &Path {
        match &self.scope {
            HookScope::Host { cwd } => cwd,
            HookScope::Project { root } => root,
        }
    }
}

fn hook_files(paths: &HookConfigPaths) -> Vec<(HookSource, PathBuf)> {
    let mut files = vec![(
        HookSource::UserHooks,
        paths.user_data_dir.join("hooks.json"),
    )];
    if let Some(home) = &paths.user_root {
        files.push((
            HookSource::UserClaudeSettings,
            home.join(".claude/settings.json"),
        ));
    }
    if let HookScope::Project { root } = &paths.scope {
        files.push((HookSource::ProjectHooks, root.join("hooks.json")));
        files.push((
            HookSource::ProjectClaudeSettings,
            root.join(".claude/settings.json"),
        ));
    }
    files
}

#[derive(Default)]
pub(crate) struct HookConfigCache {
    entries: HashMap<Vec<(HookSource, PathBuf)>, CachedHookConfig>,
}

struct CachedHookConfig {
    stamps: Vec<Option<FileStamp>>,
    config: HookConfig,
}

#[derive(PartialEq, Eq)]
struct FileStamp {
    device: u64,
    inode: u64,
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
    mode: u32,
}

impl HookConfigCache {
    pub(crate) fn load(&mut self, paths: &HookConfigPaths) -> HookConfig {
        use std::os::unix::fs::MetadataExt;
        let files = hook_files(paths);
        let stamps: Option<Vec<_>> = files
            .iter()
            .map(|(_, path)| match fs::metadata(path) {
                Ok(meta) => Some(Some(FileStamp {
                    device: meta.dev(),
                    inode: meta.ino(),
                    size: meta.size(),
                    modified: (meta.mtime(), meta.mtime_nsec()),
                    changed: (meta.ctime(), meta.ctime_nsec()),
                    mode: meta.mode(),
                })),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(None),
                Err(_) => None,
            })
            .collect();
        if let Some(stamps) = &stamps
            && let Some(cached) = self.entries.get(&files)
            && &cached.stamps == stamps
        {
            return cached.config.clone();
        }
        let config = load_hook_files(&files);
        if let Some(stamps) = stamps
            && !config
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.issue == HookIssue::Unreadable)
        {
            self.entries.insert(
                files,
                CachedHookConfig {
                    stamps,
                    config: config.clone(),
                },
            );
        } else {
            self.entries.remove(&files);
        }
        config
    }
}

pub(crate) fn project_hooks(paths: &HookConfigPaths, mut config: HookConfig) -> ProjectHooks {
    let files = hook_files(paths);
    // A file can repeat one bad entry many times; Settings lists each problem once.
    let mut unique = Vec::new();
    config.diagnostics.retain(|diagnostic| {
        let new = !unique.contains(diagnostic);
        if new {
            unique.push(diagnostic.clone());
        }
        new
    });
    ProjectHooks {
        files: files
            .into_iter()
            .map(|(source, path)| HookFile {
                exists: path.is_file(),
                source,
                path,
            })
            .collect(),
        handlers: config.handlers,
        diagnostics: config.diagnostics,
    }
}

pub(crate) fn load_hook_files(files: &[(HookSource, PathBuf)]) -> HookConfig {
    let mut config = HookConfig::default();
    let mut seen = HashMap::new();
    for &(source, ref path) in files {
        let contents = match fs::read(path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                push_diagnostic(&mut config, source, HookIssue::Unreadable);
                continue;
            }
        };
        let Ok(parsed) = serde_json::from_slice::<Value>(&contents) else {
            push_diagnostic(&mut config, source, HookIssue::InvalidJson);
            continue;
        };
        append_hook_value(&mut config, &mut seen, source, &parsed);
    }
    config
}

/// Each loaded handler's event, matcher and command, mapped to its index in the config.
type SeenHandlers = HashMap<(HookEvent, Option<String>, String), usize>;

fn append_hook_value(
    config: &mut HookConfig,
    seen: &mut SeenHandlers,
    source: HookSource,
    parsed: &Value,
) {
    let Some(hooks) = parsed.get("hooks").and_then(Value::as_object) else {
        push_diagnostic(config, source, HookIssue::NoHooksObject);
        return;
    };
    for (event_name, groups) in hooks {
        let Some(event) = HookEvent::parse(event_name) else {
            push_diagnostic(
                config,
                source,
                HookIssue::Entry("unsupported hook event was ignored"),
            );
            continue;
        };
        append_event_groups(config, seen, source, event, groups);
    }
}

fn append_event_groups(
    config: &mut HookConfig,
    seen: &mut SeenHandlers,
    source: HookSource,
    event: HookEvent,
    groups: &Value,
) {
    let Some(groups) = groups.as_array() else {
        push_diagnostic(
            config,
            source,
            HookIssue::Entry("hook event must contain matcher groups"),
        );
        return;
    };
    for group in groups {
        let matcher = match parse_matcher(config, source, group) {
            MatcherParse::Valid(matcher) => matcher,
            MatcherParse::Invalid => continue,
        };
        if !matcher
            .as_deref()
            .is_none_or(|matcher| event.accepts_matcher(matcher))
        {
            push_diagnostic(config, source, HookIssue::UnsupportedMatcher);
            continue;
        }
        let Some(handlers) = group.get("hooks").and_then(Value::as_array) else {
            push_diagnostic(
                config,
                source,
                HookIssue::Entry("matcher group must contain a hooks array"),
            );
            continue;
        };
        for handler in handlers {
            append_handler(config, seen, source, event, matcher.clone(), handler);
        }
    }
}

enum MatcherParse {
    Valid(Option<String>),
    Invalid,
}

fn parse_matcher(config: &mut HookConfig, source: HookSource, group: &Value) -> MatcherParse {
    match group.get("matcher") {
        None | Some(Value::Null) => MatcherParse::Valid(None),
        Some(Value::String(value)) if !value.trim().is_empty() => {
            MatcherParse::Valid(Some(value.clone()))
        }
        _ => {
            push_diagnostic(
                config,
                source,
                HookIssue::Entry("invalid hook matcher was ignored"),
            );
            MatcherParse::Invalid
        }
    }
}

fn append_handler(
    config: &mut HookConfig,
    seen: &mut SeenHandlers,
    source: HookSource,
    event: HookEvent,
    matcher: Option<String>,
    handler: &Value,
) {
    if handler.get("type").and_then(Value::as_str) != Some("command") {
        push_diagnostic(
            config,
            source,
            HookIssue::Entry("unsupported non-command hook handler was ignored"),
        );
        return;
    }
    let Some(command) = handler.get("command").and_then(Value::as_str) else {
        push_diagnostic(
            config,
            source,
            HookIssue::Entry("command hook handler has no command"),
        );
        return;
    };
    if command.trim().is_empty() || command.contains('\0') {
        push_diagnostic(
            config,
            source,
            HookIssue::Entry("invalid command hook handler was ignored"),
        );
        return;
    }
    let timeout = match handler.get("timeout") {
        None => DEFAULT_HOOK_TIMEOUT,
        Some(value) => match value.as_u64() {
            Some(seconds) if (1..=MAX_HOOK_TIMEOUT_SECONDS).contains(&seconds) => {
                Duration::from_secs(seconds)
            }
            _ => {
                push_diagnostic(
                    config,
                    source,
                    HookIssue::Entry("invalid command hook timeout was ignored"),
                );
                return;
            }
        },
    };
    let order = config.handlers.len();
    match seen.entry((event, matcher.clone(), command.to_owned())) {
        Entry::Occupied(kept) => {
            if let Some(kept) = config.handlers.get_mut(*kept.get()) {
                kept.skipped_duplicates.push(source);
            }
        }
        Entry::Vacant(slot) => {
            slot.insert(order);
            config.handlers.push(HookHandler {
                event,
                matcher,
                command: command.to_owned(),
                source,
                order,
                timeout,
                skipped_duplicates: Vec::new(),
            });
        }
    }
}

fn push_diagnostic(config: &mut HookConfig, source: HookSource, issue: HookIssue) {
    config.diagnostics.push(HookDiagnostic { source, issue });
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum BeforeDispatchDecision {
    Continue { additional_context: Option<String> },
    Veto { reason: String },
    Transform(Value),
}

impl BeforeDispatchDecision {
    pub(crate) fn additional_context(&self) -> Option<&str> {
        match self {
            Self::Continue {
                additional_context: Some(context),
            } => Some(context),
            Self::Continue {
                additional_context: None,
            }
            | Self::Veto { .. }
            | Self::Transform(_) => None,
        }
    }
}

pub(crate) fn user_prompt_submit_decision(
    result: &HookResult,
) -> Result<BeforeDispatchDecision, &'static str> {
    if result.blocked().is_some() {
        return Ok(BeforeDispatchDecision::Veto {
            reason: "prompt was blocked by a configured hook".to_owned(),
        });
    }
    let document = parse_hook_document(result)?;
    let output = parse_event_output_value(&document, HookEvent::UserPromptSubmit)?;
    if let Some(decision) = document.get("decision") {
        let decision = decision
            .as_str()
            .ok_or("UserPromptSubmit decision must be text")?;
        if decision == "block" {
            let reason = document
                .get("reason")
                .map(|reason| {
                    reason
                        .as_str()
                        .ok_or("UserPromptSubmit reason must be text")
                        .map(str::trim)
                })
                .transpose()?
                .filter(|reason| !reason.is_empty() && reason.len() <= 4 * 1024)
                .unwrap_or("prompt was blocked by a configured hook");
            return Ok(BeforeDispatchDecision::Veto {
                reason: reason.to_owned(),
            });
        }
        return Err("UserPromptSubmit used an unsupported decision");
    }
    let context = parse_additional_context(output)?;
    Ok(BeforeDispatchDecision::Continue {
        additional_context: context,
    })
}

pub(crate) fn pre_tool_use_decision(
    result: &HookResult,
) -> Result<BeforeDispatchDecision, &'static str> {
    if result.blocked().is_some() {
        return Ok(BeforeDispatchDecision::Veto {
            reason: "tool use was blocked by a configured hook".to_owned(),
        });
    }
    let output = parse_event_output(result, HookEvent::PreToolUse)?;
    let Some(output) = output else {
        return Ok(BeforeDispatchDecision::Continue {
            additional_context: None,
        });
    };
    if let Some(decision) = output.get("permissionDecision") {
        match decision.as_str() {
            Some("allow") => {}
            Some("deny") => {
                let reason = output
                    .get("permissionDecisionReason")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|reason| !reason.is_empty() && reason.len() <= 4 * 1024)
                    .unwrap_or("tool use was blocked by a configured hook");
                return Ok(BeforeDispatchDecision::Veto {
                    reason: reason.to_owned(),
                });
            }
            Some(_) => return Err("PreToolUse used an unsupported permission decision"),
            None => return Err("PreToolUse permissionDecision must be text"),
        }
    }
    if let Some(updated_input) = output.get("updatedInput") {
        if !updated_input.is_object() {
            return Err("updatedInput must be an object");
        }
        return Ok(BeforeDispatchDecision::Transform(updated_input.clone()));
    }
    Ok(BeforeDispatchDecision::Continue {
        additional_context: None,
    })
}

pub(crate) fn post_tool_use_feedback(result: &HookResult) -> Result<Option<String>, &'static str> {
    let output = parse_event_output(result, HookEvent::PostToolUse)?;
    parse_additional_context(output)
}

pub(crate) fn pre_compact_context(result: &HookResult) -> Result<Option<String>, &'static str> {
    // Unlike prompt and tool admission, compaction hooks cannot veto the operation.
    // Non-success and malformed output become diagnostics at the lifecycle boundary.
    parse_additional_context(parse_event_output(result, HookEvent::PreCompact)?)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum StopDecision {
    Complete,
    Continue { reason: String },
}

pub(crate) fn stop_decision(result: &HookResult) -> Result<StopDecision, &'static str> {
    let output = if let Some(output) = result.blocked() {
        let value: Value = serde_json::from_str(output.stdout.trim())
            .map_err(|_| "Stop hook output was not valid JSON")?;
        Some(
            value
                .get("hookSpecificOutput")
                .cloned()
                .ok_or("Stop exit status 2 requires a hookSpecificOutput continuation reason")?,
        )
    } else {
        parse_event_output(result, HookEvent::Stop)?
    };
    let Some(output) = output else {
        return Ok(StopDecision::Complete);
    };
    if output
        .get("hookEventName")
        .and_then(Value::as_str)
        .ok_or("Stop hook output did not identify its event")?
        != HookEvent::Stop.as_str()
    {
        return Err("Stop hook output used an unsupported event contract");
    }
    match output.get("decision").and_then(Value::as_str) {
        None | Some("complete") => Ok(StopDecision::Complete),
        Some("continue") => {
            let reason = output
                .get("reason")
                .and_then(Value::as_str)
                .ok_or("Stop continuation requires an authored reason")?
                .trim();
            if reason.is_empty() || reason.len() > 4 * 1024 {
                return Err("Stop continuation reason is empty or exceeds the size limit");
            }
            Ok(StopDecision::Continue {
                reason: reason.to_owned(),
            })
        }
        Some(_) => Err("Stop hook output used an unsupported decision"),
    }
}

fn parse_event_output(
    result: &HookResult,
    expected_event: HookEvent,
) -> Result<Option<Value>, &'static str> {
    let document = parse_hook_document(result)?;
    parse_event_output_value(&document, expected_event)
}

fn parse_hook_document(result: &HookResult) -> Result<Value, &'static str> {
    if !matches!(result.outcome, ToolOutcome::Success { .. }) {
        return Err("hook process did not exit successfully");
    }
    let stdout = &result
        .output
        .as_ref()
        .ok_or("hook process returned no output")?
        .stdout;
    if stdout.trim().is_empty() {
        return Ok(Value::Object(serde_json::Map::new()));
    }
    serde_json::from_str(stdout.trim()).map_err(|_| "hook process output was not valid JSON")
}

fn parse_event_output_value(
    value: &Value,
    expected_event: HookEvent,
) -> Result<Option<Value>, &'static str> {
    let document = value.as_object().ok_or("hook output must be an object")?;
    let Some(output) = document.get("hookSpecificOutput") else {
        return Ok(None);
    };
    if output
        .get("hookEventName")
        .and_then(Value::as_str)
        .ok_or("hook output did not identify its event")?
        != expected_event.as_str()
    {
        return Err("hook output used an unsupported event contract");
    }
    Ok(Some(output.clone()))
}

fn parse_additional_context(output: Option<Value>) -> Result<Option<String>, &'static str> {
    let Some(context) = output.and_then(|value| value.get("additionalContext").cloned()) else {
        return Ok(None);
    };
    let context = context
        .as_str()
        .ok_or("additionalContext must be text")?
        .trim();
    if context.len() > 32 * 1024 {
        return Err("additionalContext exceeded the size limit");
    }
    Ok((!context.is_empty()).then(|| {
        if redact_sensitive_text(context) == context {
            context.to_owned()
        } else {
            "[redacted sensitive hook context]".to_owned()
        }
    }))
}

pub(crate) fn session_start_context(result: &HookResult) -> Result<Option<String>, &'static str> {
    parse_additional_context(parse_event_output(result, HookEvent::SessionStart)?)
}

pub(crate) fn redact_hook_outcome(mut outcome: ToolOutcome) -> ToolOutcome {
    match &mut outcome {
        ToolOutcome::Success { content } => {
            for block in content {
                if let ContentBlock::Text { text } = block {
                    *text = redact_sensitive_text(text);
                }
            }
        }
        ToolOutcome::Error { message, .. } => *message = redact_sensitive_text(message),
        ToolOutcome::Denied { .. } | ToolOutcome::Cancelled => {}
    }
    outcome
}

pub(crate) fn redact_sensitive_text(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    if [
        "api_key",
        "api-key",
        "token",
        "secret",
        "password",
        "authorization",
        "cookie",
        "credential",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
    {
        // A credential header can place its value on any following line.
        "[redacted sensitive hook output]".to_owned()
    } else {
        text.to_owned()
    }
}

pub(crate) const SESSION_START_CONTEXT_LABEL: &str = "Context from SessionStart hooks:\n";

#[cfg(test)]
mod tests;
