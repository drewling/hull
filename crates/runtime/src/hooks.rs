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

#[derive(Clone, Debug)]
struct HookFile {
    source: HookSource,
    path: PathBuf,
}

pub(crate) fn load_hook_config(user_data_dir: &Path, project_root: &Path) -> HookConfig {
    let mut files = Vec::new();
    files.push(HookFile {
        source: HookSource {
            label: "user hooks.json",
            path: user_data_dir.join("hooks.json"),
        },
        path: user_data_dir.join("hooks.json"),
    });
    if let Some(home) = std::env::var_os("HOME") {
        let path = PathBuf::from(home).join(".claude/settings.json");
        files.push(HookFile {
            source: HookSource {
                label: "user .claude/settings.json",
                path: path.clone(),
            },
            path,
        });
    }
    let project_hooks = project_root.join("hooks.json");
    files.push(HookFile {
        source: HookSource {
            label: "project hooks.json",
            path: project_hooks.clone(),
        },
        path: project_hooks,
    });
    let project_settings = project_root.join(".claude/settings.json");
    files.push(HookFile {
        source: HookSource {
            label: "project .claude/settings.json",
            path: project_settings.clone(),
        },
        path: project_settings,
    });

    load_hook_files(files)
}

fn load_hook_files(files: Vec<HookFile>) -> HookConfig {
    let mut config = HookConfig::default();
    let mut seen = HashSet::new();
    for file in files {
        let contents = match fs::read(&file.path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                config.diagnostics.push(HookDiagnostic {
                    source: file.source,
                    message: "could not read hook configuration",
                });
                continue;
            }
        };
        let Ok(parsed) = serde_json::from_slice::<Value>(&contents) else {
            config.diagnostics.push(HookDiagnostic {
                source: file.source,
                message: "hook configuration is not valid JSON",
            });
            continue;
        };
        append_hook_value(&mut config, &mut seen, &file.source, &parsed);
    }
    config
}

#[allow(
    clippy::too_many_lines,
    reason = "This parser keeps ordered event, matcher, and handler validation beside its diagnostics."
)]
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
            config.diagnostics.push(HookDiagnostic {
                source: source.clone(),
                message: "unsupported hook event was ignored",
            });
            continue;
        };
        let Some(groups) = groups.as_array() else {
            config.diagnostics.push(HookDiagnostic {
                source: source.clone(),
                message: "hook event must contain matcher groups",
            });
            continue;
        };
        for group in groups {
            let matcher = match group.get("matcher") {
                None | Some(Value::Null) => None,
                Some(Value::String(value)) if !value.trim().is_empty() => Some(value.clone()),
                _ => {
                    config.diagnostics.push(HookDiagnostic {
                        source: source.clone(),
                        message: "invalid hook matcher was ignored",
                    });
                    continue;
                }
            };
            if event == HookEvent::SessionStart
                && matcher
                    .as_deref()
                    .is_some_and(|value| !matches!(value, "startup" | "resume"))
            {
                config.diagnostics.push(HookDiagnostic {
                    source: source.clone(),
                    message: "unsupported SessionStart matcher was ignored",
                });
                continue;
            }
            let Some(handlers) = group.get("hooks").and_then(Value::as_array) else {
                config.diagnostics.push(HookDiagnostic {
                    source: source.clone(),
                    message: "matcher group must contain a hooks array",
                });
                continue;
            };
            for handler in handlers {
                let Some(handler_type) = handler.get("type").and_then(Value::as_str) else {
                    config.diagnostics.push(HookDiagnostic {
                        source: source.clone(),
                        message: "hook handler type is missing",
                    });
                    continue;
                };
                if handler_type != "command" {
                    config.diagnostics.push(HookDiagnostic {
                        source: source.clone(),
                        message: "unsupported non-command hook handler was ignored",
                    });
                    continue;
                }
                let Some(command) = handler.get("command").and_then(Value::as_str) else {
                    config.diagnostics.push(HookDiagnostic {
                        source: source.clone(),
                        message: "command hook handler has no command",
                    });
                    continue;
                };
                if command.trim().is_empty() || command.contains('\0') {
                    config.diagnostics.push(HookDiagnostic {
                        source: source.clone(),
                        message: "invalid command hook handler was ignored",
                    });
                    continue;
                }
                let timeout = match handler.get("timeout") {
                    None => DEFAULT_HOOK_TIMEOUT,
                    Some(value) => match value.as_u64() {
                        Some(seconds) if (1..=MAX_HOOK_TIMEOUT_SECONDS).contains(&seconds) => {
                            Duration::from_secs(seconds)
                        }
                        _ => {
                            config.diagnostics.push(HookDiagnostic {
                                source: source.clone(),
                                message: "invalid command hook timeout was ignored",
                            });
                            continue;
                        }
                    },
                };
                let key = (event, matcher.clone(), command.to_owned());
                if !seen.insert(key) {
                    continue;
                }
                let order = config.handlers.len();
                config.handlers.push(HookHandler {
                    event,
                    matcher: matcher.clone(),
                    command: command.to_owned(),
                    source: source.clone(),
                    order,
                    timeout,
                });
            }
        }
    }
}

pub(crate) fn session_start_context(outcome: &ToolOutcome) -> Result<Option<String>, &'static str> {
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
    let stdout = text
        .strip_prefix("stdout:\n")
        .ok_or("hook process output could not be read")?
        .split_once("\nstderr:\n")
        .map_or_else(
            || text.strip_prefix("stdout:\n").unwrap_or(text),
            |(stdout, _)| stdout,
        );
    let value: Value = serde_json::from_str(stdout.trim())
        .map_err(|_| "hook process output was not valid JSON")?;
    let Some(output) = value.get("hookSpecificOutput") else {
        return Ok(None);
    };
    if output
        .get("hookEventName")
        .and_then(Value::as_str)
        .ok_or("hook output did not identify its event")?
        != HookEvent::SessionStart.as_str()
    {
        return Err("hook output used an unsupported event contract");
    }
    let Some(context) = output.get("additionalContext") else {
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

pub(crate) fn redact_hook_outcome(mut outcome: ToolOutcome) -> ToolOutcome {
    let ToolOutcome::Success { content } = &mut outcome else {
        return outcome;
    };
    for block in content {
        if let ContentBlock::Text { text } = block {
            *text = redact_sensitive_text(text);
        }
    }
    outcome
}

pub(crate) fn redact_sensitive_text(text: &str) -> String {
    text.lines()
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
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::{
        DEFAULT_HOOK_TIMEOUT, HookEvent, HookFile, HookSource, load_hook_files,
        redact_sensitive_text, session_start_context,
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
            HookFile {
                source: HookSource {
                    label: "user hooks.json",
                    path: user_path.clone(),
                },
                path: user_path,
            },
            HookFile {
                source: HookSource {
                    label: "project hooks.json",
                    path: project_path.clone(),
                },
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
            HookFile {
                source: HookSource {
                    label: "user hooks.json",
                    path: malformed.clone(),
                },
                path: malformed,
            },
            HookFile {
                source: HookSource {
                    label: "project hooks.json",
                    path: valid.clone(),
                },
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
    }
}
