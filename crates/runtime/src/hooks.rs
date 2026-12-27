use crate::bounded_process::ProcessOutput;
use hull_core::ToolOutcome;

pub(crate) struct HookResult {
    pub(crate) outcome: ToolOutcome,
    pub(crate) output: Option<ProcessOutput>,
}

impl HookResult {
    /// The hook's output when it exited with status 2, the Claude Code blocking status.
    pub(crate) fn blocked(&self) -> Option<&ProcessOutput> {
        self.output
            .as_ref()
            .filter(|output| output.exit_code == Some(2))
    }

    /// A status-2 block, with the hook's stderr as its reason.
    fn block_reason(&self, fallback: &str) -> Option<String> {
        self.blocked()
            .map(|output| bounded_reason(&output.stderr, fallback))
    }
}

fn bounded_reason(reason: &str, fallback: &str) -> String {
    let reason = reason.trim();
    if reason.is_empty() {
        fallback.to_owned()
    } else {
        reason.chars().take(4 * 1024).collect()
    }
}

use regex::Regex;
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{HashMap, hash_map::Entry},
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
    time::Duration,
};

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

    /// Claude Code's default for a command hook.
    #[must_use]
    pub fn default_timeout(self) -> Duration {
        Duration::from_secs(match self {
            Self::UserPromptSubmit => 30,
            _ => 600,
        })
    }

    fn is_tool_event(self) -> bool {
        matches!(self, Self::PreToolUse | Self::PostToolUse)
    }

    /// Whether `matcher` can select anything Hull sends for this event. As in Claude Code,
    /// `UserPromptSubmit` and `Stop` ignore matchers.
    fn accepts_matcher(self, matcher: &str) -> bool {
        match self {
            Self::PreToolUse | Self::PostToolUse => {
                is_name_list(matcher) || matcher == "*" || Regex::new(matcher).is_ok()
            }
            Self::SessionStart => ["startup", "resume", "clear", "compact"]
                .iter()
                .any(|source| matcher_selects(matcher, source)),
            Self::PreCompact => matcher_selects(matcher, "auto"),
            Self::UserPromptSubmit | Self::Stop => true,
        }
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

fn is_name_list(matcher: &str) -> bool {
    matcher
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "_- ,|".contains(c))
}

/// Claude Code's matcher rules: empty or `*` selects everything; a matcher of letters, digits,
/// `_`, `-`, spaces, `,` and `|` is a list of exact names; anything else is an unanchored regular
/// expression.
fn matcher_selects(matcher: &str, subject: &str) -> bool {
    if matcher.is_empty() || matcher == "*" {
        true
    } else if is_name_list(matcher) {
        matcher.split(['|', ',']).any(|name| name.trim() == subject)
    } else {
        Regex::new(matcher).is_ok_and(|regex| regex.is_match(subject))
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
    /// `.claude/settings.local.json` in the project folder.
    ProjectLocalClaudeSettings,
}

impl std::fmt::Display for HookSource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::UserHooks => "user hooks.json",
            Self::UserClaudeSettings => "user .claude/settings.json",
            Self::ProjectHooks => "project hooks.json",
            Self::ProjectClaudeSettings => "project .claude/settings.json",
            Self::ProjectLocalClaudeSettings => "project .claude/settings.local.json",
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HookHandler {
    pub event: HookEvent,
    pub matcher: Option<String>,
    pub command: String,
    /// Exec form: `command` is run directly with these arguments, without a shell.
    pub args: Option<Vec<String>>,
    /// The `if` permission rule, such as `Bash(git *)`, narrowing a tool hook.
    pub condition: Option<String>,
    /// `async`: runs without holding up the seat, and its output decides nothing.
    pub background: bool,
    pub source: HookSource,
    /// The settings file whose `disableAllHooks` turns this hook off.
    pub disabled_by: Option<HookSource>,
    pub(crate) order: usize,
    pub timeout: Duration,
    /// Later files that held the same hook; only this handler runs.
    pub skipped_duplicates: Vec<HookSource>,
}

impl HookHandler {
    /// The matcher or `if` rule that selects nothing Hull sends for this event. Settings says so
    /// on the hook: settings files are shared, so it is not a fault to report in a turn.
    #[must_use]
    pub fn never_runs(&self) -> Option<&str> {
        self.condition
            .as_deref()
            .filter(|_| !self.event.is_tool_event())
            .or_else(|| {
                self.matcher
                    .as_deref()
                    .filter(|matcher| !self.event.accepts_matcher(matcher))
            })
    }

    /// Whether this handler runs for `event` with any of `subjects`: a tool's names, a session
    /// source or a compaction trigger. `UserPromptSubmit` and `Stop` have none.
    pub(crate) fn matches(&self, event: HookEvent, subjects: &[&str]) -> bool {
        self.event == event
            && self.never_runs().is_none()
            && (subjects.is_empty()
                || self.matcher.as_deref().is_none_or(|matcher| {
                    subjects
                        .iter()
                        .any(|subject| matcher_selects(matcher, subject))
                }))
    }

    /// Whether the `if` rule allows this tool call. As in Claude Code it is best effort: a shape
    /// Hull cannot judge runs the hook.
    pub(crate) fn condition_allows(
        &self,
        names: &[&str],
        input: &Value,
        cwd: &Path,
        root: &Path,
        home: Option<&Path>,
    ) -> bool {
        let Some(rule) = self.condition.as_deref().map(str::trim) else {
            return true;
        };
        let (tool, pattern) = rule
            .strip_suffix(')')
            .and_then(|rule| rule.split_once('('))
            .map_or((rule, None), |(tool, pattern)| (tool, Some(pattern)));
        if !names.contains(&tool) {
            return false;
        }
        let Some(pattern) = pattern.filter(|pattern| *pattern != "*") else {
            return true;
        };
        let argument = |name: &str| input.get(name).and_then(Value::as_str);
        if let Some(command) = argument("command") {
            command_rule_matches(pattern, command)
        } else if let Some(path) = argument("file_path") {
            path_rule_matches(pattern, Path::new(path), cwd, root, home)
        } else {
            true
        }
    }
}

/// `Bash(git *)`: true when any command in the line matches, including substituted ones.
fn command_rule_matches(pattern: &str, command: &str) -> bool {
    let prefix = pattern
        .strip_suffix(":*")
        .or_else(|| pattern.strip_suffix(" *"))
        .filter(|prefix| !prefix.contains('*'));
    // A rule about arguments cannot be judged once the shell fills them in, so the hook runs.
    let names_arguments = prefix.unwrap_or(pattern).contains(' ');
    if names_arguments && command.contains(['$', '`']) {
        return true;
    }
    let glob = format!("(?s)^{}$", regex::escape(pattern).replace(r"\*", ".*"));
    let glob = Regex::new(&glob).ok();
    // Leading shell keywords and `VAR=value` assignments, quoted or not, are not the command.
    let leading = Regex::new(
        r#"^(?:(?:then|do|else|elif|if|while|until|time|!|[A-Za-z_]\w*\+?=(?:"[^"]*"|'[^']*'|\\.|[^\s"'\\])*)\s+)+"#,
    )
    .ok();
    command
        .split(['\n', ';', '&', '|', '(', ')', '{', '}', '`'])
        .any(|part| {
            let part = part.trim();
            let start = leading
                .as_ref()
                .and_then(|leading| leading.find(part))
                .map_or(0, |found| found.end());
            let part = &part[start..];
            match prefix {
                Some(prefix) => part
                    .strip_prefix(prefix)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with(' ')),
                None => glob.as_ref().is_none_or(|glob| glob.is_match(part)),
            }
        })
}

/// `Edit(*.ts)`: a bare name matches at any depth, `//` is absolute, `~/` the home folder, `/`
/// the project folder, and anything else is relative to the working folder.
fn path_rule_matches(
    pattern: &str,
    path: &Path,
    cwd: &Path,
    root: &Path,
    home: Option<&Path>,
) -> bool {
    let under = |base: &Path, rest: &str| {
        format!(
            "{}/{rest}",
            globset::escape(&base.to_string_lossy()).trim_end_matches('/')
        )
    };
    let pattern = if let Some(rest) = pattern.strip_prefix("//") {
        format!("/{rest}")
    } else if let Some(rest) = pattern.strip_prefix("~/") {
        home.map_or_else(|| pattern.to_owned(), |home| under(home, rest))
    } else if let Some(rest) = pattern.strip_prefix('/') {
        under(root, rest)
    } else if pattern.starts_with("**/") {
        pattern.to_owned()
    } else if !pattern.contains('/') {
        format!("**/{pattern}")
    } else {
        under(cwd, pattern.trim_start_matches("./"))
    };
    globset::GlobBuilder::new(&pattern)
        .literal_separator(true)
        .build()
        .map_or(true, |glob| glob.compile_matcher().is_match(path))
}

/// Why a hook file, or an entry in it, was not loaded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HookIssue {
    Unreadable,
    InvalidJson,
    NoHooksObject,
    /// One entry was ignored; the text says which and why.
    Entry(&'static str),
}

impl HookIssue {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::Unreadable => "could not read hook configuration",
            Self::InvalidJson => "hook configuration is not valid JSON",
            Self::NoHooksObject => "hook configuration must contain a hooks object",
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
    /// Filled from the current login shell each time Runtime looks up hook paths.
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
        files.push((
            HookSource::ProjectLocalClaudeSettings,
            root.join(".claude/settings.local.json"),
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
    /// Never holds the cache while reading: a file that will not open must not hold up others.
    pub(crate) fn load(cache: &Mutex<Self>, paths: &HookConfigPaths) -> HookConfig {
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
        let lock = || cache.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(stamps) = &stamps
            && let Some(cached) = lock().entries.get(&files)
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
            lock().entries.insert(
                files,
                CachedHookConfig {
                    stamps,
                    config: config.clone(),
                },
            );
        } else {
            lock().entries.remove(&files);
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
    // Each side's `disableAllHooks`; the last file that says decides.
    let (mut user, mut project) = (None, None);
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
        if !matches!(source, HookSource::UserHooks | HookSource::ProjectHooks)
            && let Some(off) = parsed.get("disableAllHooks").and_then(Value::as_bool)
        {
            let said = Some(off.then_some(source));
            if source == HookSource::UserClaudeSettings {
                user = said;
            } else {
                project = said;
            }
        }
        append_hook_value(&mut config, &mut seen, source, &parsed);
    }
    // A project cannot switch off the user's own hooks.
    let off = |source: &HookSource| match source {
        HookSource::UserHooks | HookSource::UserClaudeSettings => user.flatten(),
        _ => project.or(user).flatten(),
    };
    for handler in &mut config.handlers {
        // It runs while any file that holds it leaves it on.
        let copies = std::iter::once(&handler.source).chain(&handler.skipped_duplicates);
        handler.disabled_by = if copies.clone().all(|source| off(source).is_some()) {
            off(&handler.source)
        } else {
            None
        };
    }
    config
}

/// Each loaded handler's identity, mapped to its index in the config.
type SeenHandlers = HashMap<HandlerKey, usize>;

/// Event, matcher, command, arguments and `if`: what makes two entries the same hook.
type HandlerKey = (
    HookEvent,
    Option<String>,
    String,
    Option<Vec<String>>,
    Option<String>,
);

fn append_hook_value(
    config: &mut HookConfig,
    seen: &mut SeenHandlers,
    source: HookSource,
    parsed: &Value,
) {
    let claude_settings = !matches!(source, HookSource::UserHooks | HookSource::ProjectHooks);
    // Claude settings hold much besides hooks.
    if claude_settings && parsed.is_object() && parsed.get("hooks").is_none() {
        return;
    }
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
        // A matcher written for JavaScript may be a guard, so say in the chat that it is off.
        if event.is_tool_event()
            && let Some(matcher) = &matcher
            && !event.accepts_matcher(matcher)
        {
            push_diagnostic(
                config,
                source,
                HookIssue::Entry(
                    "hook never runs: Hull cannot read its matcher's regular expression (no lookahead or backreferences)",
                ),
            );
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
        Some(Value::String(value)) => {
            MatcherParse::Valid((!value.is_empty()).then(|| value.clone()))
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
        None => event.default_timeout(),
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
    let args = match handler.get("args").map(Vec::<String>::deserialize) {
        None => None,
        Some(Ok(args)) if args.iter().all(|arg| !arg.contains('\0')) => Some(args),
        Some(_) => {
            push_diagnostic(
                config,
                source,
                HookIssue::Entry("command hook with invalid args was ignored"),
            );
            return;
        }
    };
    let condition = match handler.get("if") {
        None => None,
        Some(Value::String(rule)) => Some(rule.clone()),
        Some(_) => {
            push_diagnostic(
                config,
                source,
                HookIssue::Entry("command hook with an invalid if rule was ignored"),
            );
            return;
        }
    };
    let background = ["async", "asyncRewake"]
        .iter()
        .any(|field| handler.get(*field).and_then(Value::as_bool) == Some(true));
    let order = config.handlers.len();
    let key = (
        event,
        matcher.clone(),
        command.to_owned(),
        args.clone(),
        condition.clone(),
    );
    match seen.entry(key) {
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
                args,
                condition,
                background,
                source,
                disabled_by: None,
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

/// What a hook printed: a JSON object, or plain text, which may be empty. A hook that failed is
/// heard only when its JSON blocks, which counts whatever the exit status, as in Claude Code.
enum Printed {
    Json(Value),
    Text(String),
}

impl Printed {
    fn read(result: &HookResult) -> Result<Self, &'static str> {
        const FAILED: &str = "hook process did not exit successfully";
        let succeeded = matches!(result.outcome, ToolOutcome::Success { .. });
        let stdout = match &result.output {
            Some(output) => output.stdout.trim(),
            None if succeeded => return Err("hook process returned no output"),
            None => return Err(FAILED),
        };
        if !succeeded {
            return serde_json::from_str::<Value>(stdout)
                .ok()
                .filter(blocks)
                .map(Self::Json)
                .ok_or(FAILED);
        }
        if stdout.starts_with('{') && stdout.ends_with('}') {
            serde_json::from_str(stdout)
                .map(Self::Json)
                .map_err(|_| "hook process output was not valid JSON")
        } else {
            Ok(Self::Text(stdout.to_owned()))
        }
    }
}

/// Whether the document stops a prompt, a tool call or the end of a turn.
fn blocks(document: &Value) -> bool {
    document["decision"] == "block"
        || document["continue"] == false
        || document["hookSpecificOutput"]["permissionDecision"] == "deny"
}

/// The reason of a top-level `"decision": "block"`.
fn blocked_by_decision(document: &Value, fallback: &str) -> Option<String> {
    (document.get("decision").and_then(Value::as_str) == Some("block")).then(|| {
        let reason = document.get("reason").and_then(Value::as_str);
        bounded_reason(reason.unwrap_or_default(), fallback)
    })
}

/// `hookSpecificOutput`, when the document has one for `event`.
fn specific_output(document: &Value, event: HookEvent) -> Result<Option<&Value>, &'static str> {
    let Some(output) = document.get("hookSpecificOutput") else {
        return Ok(None);
    };
    if output
        .get("hookEventName")
        .and_then(Value::as_str)
        .ok_or("hook output did not identify its event")?
        != event.as_str()
    {
        return Err("hook output used an unsupported event contract");
    }
    Ok(Some(output))
}

fn additional_context(output: Option<&Value>) -> Result<Option<String>, &'static str> {
    let Some(context) = output.and_then(|output| output.get("additionalContext")) else {
        return Ok(None);
    };
    bounded_context(context.as_str().ok_or("additionalContext must be text")?)
}

fn bounded_context(context: &str) -> Result<Option<String>, &'static str> {
    let context = context.trim();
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

/// Context for the model from an event that takes plain output as context.
fn printed_context(result: &HookResult, event: HookEvent) -> Result<Option<String>, &'static str> {
    match Printed::read(result)? {
        Printed::Text(text) => bounded_context(&text),
        Printed::Json(document) => additional_context(specific_output(&document, event)?),
    }
}

const PROMPT_BLOCKED: &str = "prompt was blocked by a configured hook";
const TOOL_BLOCKED: &str = "tool use was blocked by a configured hook";

pub(crate) fn user_prompt_submit_decision(
    result: &HookResult,
) -> Result<BeforeDispatchDecision, &'static str> {
    if let Some(reason) = result.block_reason(PROMPT_BLOCKED) {
        return Ok(BeforeDispatchDecision::Veto { reason });
    }
    if let Printed::Json(document) = Printed::read(result)? {
        if document["continue"] == false {
            let reason = document["stopReason"].as_str().unwrap_or_default();
            return Ok(BeforeDispatchDecision::Veto {
                reason: bounded_reason(reason, PROMPT_BLOCKED),
            });
        }
        if let Some(reason) = blocked_by_decision(&document, PROMPT_BLOCKED) {
            return Ok(BeforeDispatchDecision::Veto { reason });
        }
        if document.get("decision").is_some() {
            return Err("UserPromptSubmit used an unsupported decision");
        }
    }
    Ok(BeforeDispatchDecision::Continue {
        additional_context: printed_context(result, HookEvent::UserPromptSubmit)?,
    })
}

pub(crate) fn pre_tool_use_decision(
    result: &HookResult,
) -> Result<BeforeDispatchDecision, &'static str> {
    const CONTINUE: BeforeDispatchDecision = BeforeDispatchDecision::Continue {
        additional_context: None,
    };
    if let Some(reason) = result.block_reason(TOOL_BLOCKED) {
        return Ok(BeforeDispatchDecision::Veto { reason });
    }
    let Printed::Json(document) = Printed::read(result)? else {
        return Ok(CONTINUE);
    };
    if let Some(reason) = blocked_by_decision(&document, TOOL_BLOCKED) {
        return Ok(BeforeDispatchDecision::Veto { reason });
    }
    let Some(output) = specific_output(&document, HookEvent::PreToolUse)? else {
        return Ok(CONTINUE);
    };
    if let Some(decision) = output.get("permissionDecision") {
        let fallback = match decision.as_str() {
            Some("allow") => None,
            Some("deny") => Some(TOOL_BLOCKED),
            // Hull has no permission prompt to hand the call to.
            Some("ask" | "defer") => {
                Some("a configured hook asked for confirmation, which Hull does not prompt for")
            }
            Some(_) => return Err("PreToolUse used an unsupported permission decision"),
            None => return Err("PreToolUse permissionDecision must be text"),
        };
        if let Some(fallback) = fallback {
            let reason = output
                .get("permissionDecisionReason")
                .and_then(Value::as_str);
            return Ok(BeforeDispatchDecision::Veto {
                reason: bounded_reason(reason.unwrap_or_default(), fallback),
            });
        }
    }
    match output.get("updatedInput") {
        Some(input) if input.is_object() => Ok(BeforeDispatchDecision::Transform(input.clone())),
        Some(_) => Err("updatedInput must be an object"),
        None => Ok(CONTINUE),
    }
}

/// What a `PostToolUse` hook tells the seat about the call that just ran.
pub(crate) fn post_tool_use_feedback(result: &HookResult) -> Result<Option<String>, &'static str> {
    if let Some(reason) = result.block_reason("a configured hook reported a problem") {
        return Ok(Some(reason));
    }
    let Printed::Json(document) = Printed::read(result)? else {
        return Ok(None);
    };
    let context = additional_context(specific_output(&document, HookEvent::PostToolUse)?)?;
    let feedback = [
        blocked_by_decision(&document, "a configured hook reported a problem"),
        context,
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();
    Ok((!feedback.is_empty()).then(|| feedback.join("\n")))
}

pub(crate) fn pre_compact_context(result: &HookResult) -> Result<Option<String>, &'static str> {
    // Unlike prompt and tool admission, compaction hooks cannot veto the operation.
    // Non-success and malformed output become diagnostics at the lifecycle boundary.
    printed_context(result, HookEvent::PreCompact)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum StopDecision {
    Complete,
    Continue { reason: String },
}

pub(crate) fn stop_decision(result: &HookResult) -> Result<StopDecision, &'static str> {
    const FALLBACK: &str = "a configured hook asked the turn to continue";
    if let Some(reason) = result.block_reason(FALLBACK) {
        return Ok(StopDecision::Continue { reason });
    }
    let Printed::Json(document) = Printed::read(result)? else {
        return Ok(StopDecision::Complete);
    };
    if document.get("continue").and_then(Value::as_bool) == Some(false) {
        return Ok(StopDecision::Complete);
    }
    let context = additional_context(specific_output(&document, HookEvent::Stop)?)?;
    Ok(blocked_by_decision(&document, FALLBACK)
        .or(context)
        .map_or(StopDecision::Complete, |reason| StopDecision::Continue {
            reason,
        }))
}

pub(crate) fn session_start_context(result: &HookResult) -> Result<Option<String>, &'static str> {
    printed_context(result, HookEvent::SessionStart)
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
