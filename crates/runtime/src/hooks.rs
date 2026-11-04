use hull_core::{ContentBlock, ToolOutcome};
use serde_json::Value;
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

pub(crate) const DEFAULT_HOOK_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_HOOK_TIMEOUT_SECONDS: u64 = 24 * 60 * 60;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum HookEvent {
    SessionStart,
    UserPromptSubmit,
    PreToolUse,
    PostToolUse,
    PreCompact,
    Stop,
}

impl HookEvent {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::SessionStart => "SessionStart",
            Self::UserPromptSubmit => "UserPromptSubmit",
            Self::PreToolUse => "PreToolUse",
            Self::PostToolUse => "PostToolUse",
            Self::PreCompact => "PreCompact",
            Self::Stop => "Stop",
        }
    }

    fn parse(value: &str) -> Option<Self> {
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

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct HookHandler {
    pub(crate) event: HookEvent,
    pub(crate) matcher: Option<String>,
    pub(crate) command: String,
    pub(crate) source: HookSource,
    pub(crate) order: usize,
    pub(crate) timeout: Duration,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct HookSource {
    label: &'static str,
    path: PathBuf,
}

impl HookSource {
    pub(crate) fn label(&self) -> &'static str {
        self.label
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct HookDiagnostic {
    pub(crate) source: HookSource,
    pub(crate) message: &'static str,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct HookConfig {
    pub(crate) handlers: Vec<HookHandler>,
    pub(crate) diagnostics: Vec<HookDiagnostic>,
}

#[derive(Clone, Debug)]
pub(crate) struct HookConfigPaths {
    pub(crate) user_data_dir: PathBuf,
    pub(crate) project_root: PathBuf,
}

pub(crate) fn load_hook_config(user_data_dir: &Path, project_root: &Path) -> HookConfig {
    let mut files = vec![HookSource {
        label: "user hooks.json",
        path: user_data_dir.join("hooks.json"),
    }];
    if let Some(home) = std::env::var_os("HOME") {
        files.push(HookSource {
            label: "user .claude/settings.json",
            path: PathBuf::from(home).join(".claude/settings.json"),
        });
    }
    files.push(HookSource {
        label: "project hooks.json",
        path: project_root.join("hooks.json"),
    });
    files.push(HookSource {
        label: "project .claude/settings.json",
        path: project_root.join(".claude/settings.json"),
    });

    load_hook_files(files)
}

fn load_hook_files(files: Vec<HookSource>) -> HookConfig {
    let mut config = HookConfig::default();
    let mut seen = HashSet::new();
    for source in files {
        let contents = match fs::read(&source.path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                config.diagnostics.push(HookDiagnostic {
                    source,
                    message: "could not read hook configuration",
                });
                continue;
            }
        };
        let Ok(parsed) = serde_json::from_slice::<Value>(&contents) else {
            config.diagnostics.push(HookDiagnostic {
                source,
                message: "hook configuration is not valid JSON",
            });
            continue;
        };
        append_hook_value(&mut config, &mut seen, &source, &parsed);
    }
    config
}

fn append_hook_value(
    config: &mut HookConfig,
    seen: &mut HashSet<(HookEvent, Option<String>, String)>,
    source: &HookSource,
    parsed: &Value,
) {
    let Some(hooks) = parsed.get("hooks").and_then(Value::as_object) else {
        config.diagnostics.push(HookDiagnostic {
            source: source.clone(),
            message: "hook configuration must contain a hooks object",
        });
        return;
    };
    for (event_name, groups) in hooks {
        let Some(event) = HookEvent::parse(event_name) else {
            push_diagnostic(config, source, "unsupported hook event was ignored");
            continue;
        };
        append_event_groups(config, seen, source, event, groups);
    }
}

fn append_event_groups(
    config: &mut HookConfig,
    seen: &mut HashSet<(HookEvent, Option<String>, String)>,
    source: &HookSource,
    event: HookEvent,
    groups: &Value,
) {
    let Some(groups) = groups.as_array() else {
        push_diagnostic(config, source, "hook event must contain matcher groups");
        return;
    };
    for group in groups {
        let matcher = match parse_matcher(config, source, group) {
            MatcherParse::Valid(matcher) => matcher,
            MatcherParse::Invalid => continue,
        };
        if event == HookEvent::SessionStart
            && matcher
                .as_deref()
                .is_some_and(|value| !matches!(value, "startup" | "resume"))
        {
            continue;
        }
        let Some(handlers) = group.get("hooks").and_then(Value::as_array) else {
            push_diagnostic(config, source, "matcher group must contain a hooks array");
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

fn parse_matcher(config: &mut HookConfig, source: &HookSource, group: &Value) -> MatcherParse {
    match group.get("matcher") {
        None | Some(Value::Null) => MatcherParse::Valid(None),
        Some(Value::String(value)) if !value.trim().is_empty() => {
            MatcherParse::Valid(Some(value.clone()))
        }
        _ => {
            push_diagnostic(config, source, "invalid hook matcher was ignored");
            MatcherParse::Invalid
        }
    }
}

fn append_handler(
    config: &mut HookConfig,
    seen: &mut HashSet<(HookEvent, Option<String>, String)>,
    source: &HookSource,
    event: HookEvent,
    matcher: Option<String>,
    handler: &Value,
) {
    if handler.get("type").and_then(Value::as_str) != Some("command") {
        push_diagnostic(
            config,
            source,
            "unsupported non-command hook handler was ignored",
        );
        return;
    }
    let Some(command) = handler.get("command").and_then(Value::as_str) else {
        push_diagnostic(config, source, "command hook handler has no command");
        return;
    };
    if command.trim().is_empty() || command.contains('\0') {
        push_diagnostic(config, source, "invalid command hook handler was ignored");
        return;
    }
    let timeout = match handler.get("timeout") {
        None => DEFAULT_HOOK_TIMEOUT,
        Some(value) => match value.as_u64() {
            Some(seconds) if (1..=MAX_HOOK_TIMEOUT_SECONDS).contains(&seconds) => {
                Duration::from_secs(seconds)
            }
            _ => {
                push_diagnostic(config, source, "invalid command hook timeout was ignored");
                return;
            }
        },
    };
    if !seen.insert((event, matcher.clone(), command.to_owned())) {
        return;
    }
    let order = config.handlers.len();
    config.handlers.push(HookHandler {
        event,
        matcher,
        command: command.to_owned(),
        source: source.clone(),
        order,
        timeout,
    });
}

fn push_diagnostic(config: &mut HookConfig, source: &HookSource, message: &'static str) {
    config.diagnostics.push(HookDiagnostic {
        source: source.clone(),
        message,
    });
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
    outcome: &ToolOutcome,
) -> Result<BeforeDispatchDecision, &'static str> {
    if let ToolOutcome::Error { code, .. } = outcome
        && code == "process_exit_2"
    {
        return Ok(BeforeDispatchDecision::Veto {
            reason: "prompt was blocked by a configured hook".to_owned(),
        });
    }
    let document = parse_hook_document(outcome)?;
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
    outcome: &ToolOutcome,
) -> Result<BeforeDispatchDecision, &'static str> {
    if let ToolOutcome::Error { code, .. } = outcome
        && code == "process_exit_2"
    {
        return Ok(BeforeDispatchDecision::Veto {
            reason: pre_tool_use_veto_reason("tool use was blocked by a configured hook", outcome),
        });
    }
    let output = parse_event_output(outcome, HookEvent::PreToolUse)?;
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
                    reason: pre_tool_use_veto_reason(reason, outcome),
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

fn pre_tool_use_veto_reason(reason: &str, outcome: &ToolOutcome) -> String {
    let text = match outcome {
        ToolOutcome::Success { content } => content.iter().find_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        }),
        ToolOutcome::Error { message, .. } => Some(message.as_str()),
        ToolOutcome::Denied { .. } | ToolOutcome::Unknown { .. } | ToolOutcome::Cancelled => None,
    };
    let stderr = text
        .and_then(|text| text.split_once("\nstderr:").map(|(_, stderr)| stderr))
        .map(|stderr| {
            stderr
                .trim_start_matches(['\n', ' '])
                .lines()
                .next()
                .unwrap_or_default()
        })
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(redact_sensitive_text);
    match stderr {
        Some(stderr) => format!("{reason}\nHook stderr: {stderr}"),
        None => reason.to_owned(),
    }
}

pub(crate) fn post_tool_use_feedback(
    outcome: &ToolOutcome,
) -> Result<Option<String>, &'static str> {
    let output = parse_event_output(outcome, HookEvent::PostToolUse)?;
    parse_additional_context(output)
}

pub(crate) fn pre_compact_context(outcome: &ToolOutcome) -> Result<Option<String>, &'static str> {
    // Unlike prompt and tool admission, compaction hooks cannot veto the operation.
    // Non-success and malformed output become diagnostics at the lifecycle boundary.
    parse_additional_context(parse_event_output(outcome, HookEvent::PreCompact)?)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum StopDecision {
    Complete,
    Continue { reason: String },
}

pub(crate) fn stop_decision(outcome: &ToolOutcome) -> Result<StopDecision, &'static str> {
    let output =
        match outcome {
            ToolOutcome::Success { .. } => parse_event_output(outcome, HookEvent::Stop)?,
            ToolOutcome::Error { code, message } if code == "process_exit_2" => {
                let (_, output) = message
                    .split_once("\nstdout:\n")
                    .ok_or("Stop hook output was unavailable")?;
                let stdout = output
                    .split_once("\nstderr:")
                    .map_or(output, |(stdout, _)| stdout);
                let value: Value = serde_json::from_str(stdout.trim())
                    .map_err(|_| "Stop hook output was not valid JSON")?;
                Some(value.get("hookSpecificOutput").cloned().ok_or(
                    "Stop exit status 2 requires a hookSpecificOutput continuation reason",
                )?)
            }
            _ => return Err("Stop hook process did not return a supported result"),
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
    outcome: &ToolOutcome,
    expected_event: HookEvent,
) -> Result<Option<Value>, &'static str> {
    let document = parse_hook_document(outcome)?;
    parse_event_output_value(&document, expected_event)
}

fn parse_hook_document(outcome: &ToolOutcome) -> Result<Value, &'static str> {
    let ToolOutcome::Success { content } = outcome else {
        return Err("hook process did not exit successfully");
    };
    let text = content
        .iter()
        .find_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .ok_or("hook process returned no output")?;
    let stdout = process_stdout(text)?;
    if stdout.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(stdout.trim()).map_err(|_| "hook process output was not valid JSON")
}

fn parse_event_output_value(
    value: &Value,
    expected_event: HookEvent,
) -> Result<Option<Value>, &'static str> {
    let Some(output) = value.get("hookSpecificOutput") else {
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

fn process_stdout(text: &str) -> Result<&str, &'static str> {
    let text = text
        .strip_prefix("stdout:\n")
        .ok_or("hook process output could not be read")?;
    Ok(text
        .split_once("\nstderr:")
        .map_or(text, |(stdout, _)| stdout))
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
    Ok((!context.is_empty()).then(|| context.to_owned()))
}

pub(crate) fn session_start_context(outcome: &ToolOutcome) -> Result<Option<String>, &'static str> {
    parse_additional_context(parse_event_output(outcome, HookEvent::SessionStart)?)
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
        ToolOutcome::Denied { .. } | ToolOutcome::Unknown { .. } | ToolOutcome::Cancelled => {}
    }
    outcome
}

pub(crate) fn redact_sensitive_text(text: &str) -> String {
    let has_trailing_newline = text.ends_with('\n');
    let mut redacted = text
        .lines()
        .map(|line| {
            let lower = line.to_ascii_lowercase();
            if [
                "api_key",
                "api-key",
                "token",
                "secret",
                "password",
                "authorization",
            ]
            .iter()
            .any(|marker| lower.contains(marker))
            {
                "[redacted sensitive hook output]"
            } else {
                line
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    if has_trailing_newline {
        redacted.push('\n');
    }
    redacted
}

pub(crate) const SESSION_START_CONTEXT_LABEL: &str = "Context from SessionStart hooks:\n";

/// Returns the transcript-safe display copy of a `SessionStart` context message.
/// The original message remains unchanged for provider input and persistence.
#[must_use]
pub fn session_start_context_display_copy(text: &str) -> Option<String> {
    let context = text.strip_prefix(SESSION_START_CONTEXT_LABEL)?;
    Some(format!(
        "{SESSION_START_CONTEXT_LABEL}{}",
        redact_sensitive_text(context)
    ))
}

#[cfg(test)]
mod tests {
    use super::{
        BeforeDispatchDecision, DEFAULT_HOOK_TIMEOUT, HookEvent, HookSource, load_hook_files,
        post_tool_use_feedback, pre_tool_use_decision, redact_hook_outcome, redact_sensitive_text,
        session_start_context, stop_decision, user_prompt_submit_decision,
    };
    use hull_core::{ContentBlock, ToolOutcome};
    use std::{fs, time::Duration};

    #[test]
    fn valid_entries_survive_bad_handlers_and_imported_duplicates_run_once_in_source_order() {
        let directory = tempfile::tempdir().unwrap();
        let user_path = directory.path().join("user-hooks.json");
        let project_path = directory.path().join("project-hooks.json");
        fs::write(
            &user_path,
            r#"{"hooks":{"SessionStart":[{"matcher":"startup","hooks":[{"type":"command","command":"echo session","timeout":12},{"type":"http","url":"https://ignored.invalid"},{"type":"command","command":"echo session","timeout":12}]}],"NotASupportedEvent":[{"hooks":[]}]}}"#,
        )
        .unwrap();
        fs::write(
            &project_path,
            r#"{"hooks":{"SessionStart":[{"matcher":"startup","hooks":[{"type":"command","command":"echo session","timeout":12},{"type":"command","command":"echo project"}]}]}}"#,
        )
        .unwrap();
        let config = load_hook_files(vec![
            HookSource {
                label: "user hooks.json",
                path: user_path,
            },
            HookSource {
                label: "project hooks.json",
                path: project_path,
            },
        ]);

        assert_eq!(config.handlers.len(), 2);
        assert_eq!(config.handlers[0].event, HookEvent::SessionStart);
        assert_eq!(config.handlers[0].matcher.as_deref(), Some("startup"));
        assert_eq!(config.handlers[0].command, "echo session");
        assert_eq!(config.handlers[0].source.label(), "user hooks.json");
        assert_eq!(config.handlers[0].order, 0);
        assert_eq!(config.handlers[0].timeout, Duration::from_secs(12));
        assert_eq!(config.handlers[1].command, "echo project");
        assert_eq!(config.handlers[1].source.label(), "project hooks.json");
        assert_eq!(config.handlers[1].order, 1);
        assert_eq!(config.handlers[1].timeout, DEFAULT_HOOK_TIMEOUT);
        assert_eq!(config.diagnostics.len(), 2);
        assert!(config.diagnostics.iter().any(|diagnostic| {
            diagnostic.message == "unsupported non-command hook handler was ignored"
        }));
        assert!(
            config
                .diagnostics
                .iter()
                .any(|diagnostic| { diagnostic.message == "unsupported hook event was ignored" })
        );
    }

    #[test]
    fn malformed_json_does_not_hide_valid_hooks_from_another_source() {
        let directory = tempfile::tempdir().unwrap();
        let malformed = directory.path().join("malformed.json");
        let valid = directory.path().join("valid.json");
        fs::write(&malformed, b"{").unwrap();
        fs::write(
            &valid,
            r#"{"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"echo ok"}]}]}}"#,
        )
        .unwrap();
        let config = load_hook_files(vec![
            HookSource {
                label: "user hooks.json",
                path: malformed,
            },
            HookSource {
                label: "project hooks.json",
                path: valid,
            },
        ]);

        assert_eq!(config.handlers.len(), 1);
        assert_eq!(config.handlers[0].command, "echo ok");
        assert_eq!(config.diagnostics.len(), 1);
        assert_eq!(config.diagnostics[0].source.label(), "user hooks.json");
        assert_eq!(
            config.diagnostics[0].message,
            "hook configuration is not valid JSON"
        );
    }

    #[test]
    fn session_start_accepts_only_matching_bounded_context_and_redacts_sensitive_lines() {
        let outcome = ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "stdout:\n{\"hookSpecificOutput\":{\"hookEventName\":\"SessionStart\",\"additionalContext\":\"Use the project guide.\"}}\nstderr:\n".into(),
            }],
        };
        assert_eq!(
            session_start_context(&outcome).unwrap().as_deref(),
            Some("Use the project guide.")
        );

        let wrong_event = ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "stdout:\n{\"hookSpecificOutput\":{\"hookEventName\":\"Stop\",\"additionalContext\":\"do not apply\"}}\nstderr:\n".into(),
            }],
        };
        assert!(session_start_context(&wrong_event).is_err());
        assert_eq!(
            redact_sensitive_text("safe output\nOPENAI_API_KEY=secret-value"),
            "safe output\n[redacted sensitive hook output]"
        );
        let framed_output = "stdout:\n{}\nstderr:\n";
        assert_eq!(redact_sensitive_text(framed_output), framed_output);
        assert_eq!(
            super::session_start_context_display_copy(
                "Context from SessionStart hooks:\nHOOK_SECRET_CONTEXT_MARKER\nKeep this line"
            )
            .as_deref(),
            Some(
                "Context from SessionStart hooks:\n[redacted sensitive hook output]\nKeep this line"
            )
        );
    }

    #[test]
    fn empty_successful_stdout_is_no_output_but_nonempty_invalid_json_is_rejected() {
        let empty = ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "stdout:\n\nstderr:\n".into(),
            }],
        };
        assert_eq!(
            user_prompt_submit_decision(&empty).unwrap(),
            BeforeDispatchDecision::Continue {
                additional_context: None
            }
        );

        let invalid = ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "stdout:\nnot-json\nstderr:\n".into(),
            }],
        };
        assert!(user_prompt_submit_decision(&invalid).is_err());
    }

    #[test]
    fn prompt_and_tool_hooks_apply_only_their_explicit_event_contracts() {
        let veto = ToolOutcome::Error {
            code: "process_exit_2".into(),
            message: "blocked by policy".into(),
        };
        assert_eq!(
            user_prompt_submit_decision(&veto).unwrap(),
            BeforeDispatchDecision::Veto {
                reason: "prompt was blocked by a configured hook".into()
            }
        );

        let prompt_block = ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "stdout:\n{\"decision\":\"block\",\"reason\":\"prompt policy\"}\nstderr:\n"
                    .into(),
            }],
        };
        assert_eq!(
            user_prompt_submit_decision(&prompt_block).unwrap(),
            BeforeDispatchDecision::Veto {
                reason: "prompt policy".into()
            }
        );

        let transformed = ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "stdout:\n{\"hookSpecificOutput\":{\"hookEventName\":\"PreToolUse\",\"updatedInput\":{\"path\":\"safe.txt\"}}}\nstderr:\n".into(),
            }],
        };
        assert_eq!(
            pre_tool_use_decision(&transformed).unwrap(),
            BeforeDispatchDecision::Transform(serde_json::json!({"path":"safe.txt"}))
        );

        let denied = ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "stdout:\n{\"hookSpecificOutput\":{\"hookEventName\":\"PreToolUse\",\"permissionDecision\":\"deny\",\"permissionDecisionReason\":\"tool policy\",\"updatedInput\":{\"path\":\"unsafe.txt\"}}}\nstderr:\nblocked by policy\ninternal detail".into(),
            }],
        };
        assert_eq!(
            pre_tool_use_decision(&denied).unwrap(),
            BeforeDispatchDecision::Veto {
                reason: "tool policy\nHook stderr: blocked by policy".into()
            }
        );

        let wrong_event = ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "stdout:\n{\"hookSpecificOutput\":{\"hookEventName\":\"UserPromptSubmit\",\"updatedInput\":{}}}\nstderr:\n".into(),
            }],
        };
        assert!(pre_tool_use_decision(&wrong_event).is_err());

        let redacted_error = redact_hook_outcome(ToolOutcome::Error {
            code: "process_exit_2".into(),
            message: "blocked\nAPI_KEY=private".into(),
        });
        assert!(
            matches!(redacted_error, ToolOutcome::Error { message, .. } if message.contains("[redacted sensitive hook output]"))
        );
    }

    #[test]
    fn stop_requires_an_authored_reason_for_exit_two_continuation() {
        let continuation = ToolOutcome::Error {
            code: "process_exit_2".into(),
            message: "exit_status: Some(2)\nstdout:\n{\"hookSpecificOutput\":{\"hookEventName\":\"Stop\",\"decision\":\"continue\",\"reason\":\"Finish the requested test.\"}}\nstderr:\n".into(),
        };
        assert_eq!(
            stop_decision(&continuation).unwrap(),
            super::StopDecision::Continue {
                reason: "Finish the requested test.".into()
            }
        );

        let missing_reason = ToolOutcome::Error {
            code: "process_exit_2".into(),
            message: "exit_status: Some(2)\nstdout:\n{\"hookSpecificOutput\":{\"hookEventName\":\"Stop\",\"decision\":\"continue\"}}\nstderr:\n".into(),
        };
        assert!(stop_decision(&missing_reason).is_err());
    }

    #[test]
    fn post_tool_use_accepts_bounded_feedback_and_rejects_other_event_output() {
        let output = ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "stdout:\n{\"hookSpecificOutput\":{\"hookEventName\":\"PostToolUse\",\"additionalContext\":\"Recorded result checked\"}}\nstderr:\n".into(),
            }],
        };
        assert_eq!(
            post_tool_use_feedback(&output).unwrap().as_deref(),
            Some("Recorded result checked")
        );

        let wrong_event = ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "stdout:\n{\"hookSpecificOutput\":{\"hookEventName\":\"PreToolUse\",\"additionalContext\":\"ignored\"}}\nstderr:\n".into(),
            }],
        };
        assert!(post_tool_use_feedback(&wrong_event).is_err());
    }
}
