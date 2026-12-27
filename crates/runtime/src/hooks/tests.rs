use super::{
    BeforeDispatchDecision, HookResult, post_tool_use_feedback, pre_tool_use_decision,
    redact_sensitive_text, session_start_context, stop_decision, user_prompt_submit_decision,
};
use crate::bounded_process::ProcessOutput;
use hull_core::ToolOutcome;

fn result(code: i32, stdout: &str) -> HookResult {
    HookResult {
        outcome: if code == 0 {
            ToolOutcome::Success {
                content: Vec::new(),
            }
        } else {
            ToolOutcome::Error {
                code: "process_failed".into(),
                message: "failure".into(),
            }
        },
        output: Some(ProcessOutput {
            exit_code: Some(code),
            stdout: stdout.into(),
            stderr: String::new(),
        }),
    }
}

#[test]
fn hook_decisions_use_structured_output_and_validate_event() {
    let session = result(
        0,
        r#"{"hookSpecificOutput":{"hookEventName":"SessionStart","additionalContext":"Use the project guide."}}"#,
    );
    assert_eq!(
        session_start_context(&session).unwrap().as_deref(),
        Some("Use the project guide.")
    );
    assert!(pre_tool_use_decision(&session).is_err());
    // Plain output is context, as in Claude Code; a broken JSON object is an error.
    assert_eq!(
        session_start_context(&result(0, "not json\n"))
            .unwrap()
            .as_deref(),
        Some("not json")
    );
    assert!(session_start_context(&result(0, "{not json}")).is_err());
    assert!(session_start_context(&result(1, "failed")).is_err());
    // A block printed as JSON counts whatever the exit status.
    let deny = r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"no"}}"#;
    assert_eq!(
        pre_tool_use_decision(&result(1, deny)).unwrap(),
        BeforeDispatchDecision::Veto {
            reason: "no".into()
        }
    );
    assert_eq!(
        user_prompt_submit_decision(&result(0, r#"{"continue":false,"stopReason":"stop"}"#))
            .unwrap(),
        BeforeDispatchDecision::Veto {
            reason: "stop".into()
        }
    );
    assert_eq!(
        user_prompt_submit_decision(&result(2, "")).unwrap(),
        BeforeDispatchDecision::Veto {
            reason: "prompt was blocked by a configured hook".into()
        }
    );
    let prompt_block = result(0, r#"{"decision":"block","reason":"prompt policy"}"#);
    assert_eq!(
        user_prompt_submit_decision(&prompt_block).unwrap(),
        BeforeDispatchDecision::Veto {
            reason: "prompt policy".into()
        }
    );
    let transformed = result(
        0,
        r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","updatedInput":{"path":"safe.txt"}}}"#,
    );
    assert_eq!(
        pre_tool_use_decision(&transformed).unwrap(),
        BeforeDispatchDecision::Transform(serde_json::json!({"path":"safe.txt"}))
    );
    let denied = result(
        0,
        r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"tool policy","updatedInput":{"path":"unsafe.txt"}}}"#,
    );
    assert_eq!(
        pre_tool_use_decision(&denied).unwrap(),
        BeforeDispatchDecision::Veto {
            reason: "tool policy".into()
        }
    );
    let post = result(
        0,
        r#"{"hookSpecificOutput":{"hookEventName":"PostToolUse","additionalContext":"checked"}}"#,
    );
    assert_eq!(
        post_tool_use_feedback(&post).unwrap().as_deref(),
        Some("checked")
    );
    assert!(post_tool_use_feedback(&result(1, "{}")).is_err());
    let mut with_stderr = result(
        0,
        r#"{"hookSpecificOutput":{"hookEventName":"PostToolUse","additionalContext":"stdout: checked"}}"#,
    );
    with_stderr.output.as_mut().unwrap().stderr = "stderr: ignored".into();
    assert_eq!(
        post_tool_use_feedback(&with_stderr).unwrap().as_deref(),
        Some("stdout: checked")
    );
    for blocked in [
        r#"{"decision":"block","reason":"Finish the test."}"#,
        r#"{"hookSpecificOutput":{"hookEventName":"Stop","additionalContext":"Finish the test."}}"#,
    ] {
        assert_eq!(
            stop_decision(&result(0, blocked)).unwrap(),
            super::StopDecision::Continue {
                reason: "Finish the test.".into()
            }
        );
    }
    assert!(matches!(
        stop_decision(&result(2, "")).unwrap(),
        super::StopDecision::Continue { .. }
    ));
    assert_eq!(
        stop_decision(&result(0, "done")).unwrap(),
        super::StopDecision::Complete
    );
    let blocked_call = result(0, r#"{"decision":"block","reason":"tool policy"}"#);
    assert_eq!(
        pre_tool_use_decision(&blocked_call).unwrap(),
        BeforeDispatchDecision::Veto {
            reason: "tool policy".into()
        }
    );
    assert_eq!(
        post_tool_use_feedback(&blocked_call).unwrap().as_deref(),
        Some("tool policy")
    );
    assert_eq!(
        redact_sensitive_text("safe output\nOPENAI_API_KEY=secret-value"),
        "[redacted sensitive hook output]"
    );
}

#[test]
fn hooks_select_and_load_as_in_claude_code() {
    use super::{HookEvent, HookSource, load_hook_files};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hooks.json");
    let group = |matcher: &str| serde_json::json!({"matcher": matcher, "hooks": [{"type":"command", "command":"true"}]});
    let config = serde_json::json!({"hooks": {
        "PreToolUse": [group("Write|Edit"), group("Edit, Read"), group("^Note"), group("mcp__git__.*"), group(""), group("Bash"), group("("), group("Bash")],
        "SessionStart": [group("startup|resume"), group("^(startup|resume|clear|compact|fork)$"), group("fork")],
        "PreCompact": [group("auto"), group("manual")],
        "Stop": [group("other")],
        "UserPromptSubmit": [{"hooks": [
            {"type":"command", "command":"true", "if":"Bash(git *)"},
            {"type":"command", "command":"true", "args":[], "async":true}
        ]}]
    }});
    std::fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
    let loaded = load_hook_files(&[(HookSource::UserHooks, path.clone())]);
    // `(` on a tool event is said in the chat.
    assert_eq!(loaded.diagnostics.len(), 1, "{:?}", loaded.diagnostics);
    let never_run = loaded
        .handlers
        .iter()
        .filter_map(|handler| handler.never_runs())
        .collect::<Vec<_>>();
    assert_eq!(never_run.len(), 4, "{never_run:?}");
    assert!(
        ["(", "fork", "manual", "Bash(git *)"]
            .iter()
            .all(|rule| never_run.contains(rule))
    );
    assert_eq!(loaded.handlers[5].skipped_duplicates.len(), 1);
    let matches = |event, subjects: &[&str]| {
        loaded
            .handlers
            .iter()
            .filter(|handler| handler.matches(event, subjects))
            .count()
    };
    assert_eq!(matches(HookEvent::PreToolUse, &["Edit"]), 3);
    assert_eq!(matches(HookEvent::PreToolUse, &["MultiEdit"]), 1);
    assert_eq!(matches(HookEvent::PreToolUse, &["NotebookEdit"]), 2);
    assert_eq!(matches(HookEvent::PreToolUse, &["mcp__git__log"]), 2);
    assert_eq!(matches(HookEvent::PreToolUse, &["Bash", "shell"]), 2);
    assert_eq!(matches(HookEvent::SessionStart, &["resume"]), 2);
    assert_eq!(matches(HookEvent::SessionStart, &["compact"]), 1);
    assert_eq!(matches(HookEvent::Stop, &[]), 1);
    assert_eq!(matches(HookEvent::UserPromptSubmit, &[]), 1);

    let rule = |rule: &str, input: serde_json::Value| {
        let mut handler = loaded.handlers[0].clone();
        handler.condition = Some(rule.into());
        handler.condition_allows(
            &["Bash", "Edit"],
            &input,
            std::path::Path::new("/repo/sub"),
            std::path::Path::new("/repo"),
            Some(std::path::Path::new("/home/me")),
        )
    };
    let command = |command: &str| serde_json::json!({"command": command});
    assert!(rule("Bash(git *)", command("cd a && FOO=1 git push")));
    assert!(rule("Bash(git:*)", command("git")));
    assert!(!rule("Bash(git *)", command("gitk --all")));
    assert!(rule("Bash(rm *)", command("echo $(rm x)")));
    assert!(!rule("Bash(rm *)", command("echo $(date)")));
    assert!(rule("Bash(git push *)", command("git $ACTION")));
    assert!(rule(
        "Bash(git *)",
        command(r#"GIT_SSH_COMMAND="ssh -i key" git push"#)
    ));
    assert!(rule("Bash(git *)", command("(git push)")));
    assert!(!rule("Write(*.ts)", command("git status")));
    let file = |path: &str| serde_json::json!({"file_path": path});
    assert!(rule("Edit(*.ts)", file("/repo/a/b.ts")));
    assert!(!rule("Edit(*.ts)", file("/repo/a/b.rs")));
    assert!(rule("Edit(/src/**)", file("/repo/src/a.rs")));
    assert!(rule("Edit(~/notes/*)", file("/home/me/notes/a")));
    assert!(!rule("Edit(lib/**)", file("/repo/lib/a")));

    // The project's local settings win over the user's for its own hooks, and neither project
    // file can switch off the user's.
    let settings = |name: &str, off: bool| {
        let file = dir.path().join(name);
        let value = serde_json::json!({"disableAllHooks": off, "hooks": {
            "Stop": [{"hooks": [{"type":"command", "command": name}]}]
        }});
        std::fs::write(&file, serde_json::to_vec(&value).unwrap()).unwrap();
        file
    };
    let running = |user: bool, project: bool| {
        load_hook_files(&[
            (HookSource::UserClaudeSettings, settings("user.json", user)),
            (
                HookSource::ProjectLocalClaudeSettings,
                settings("local.json", project),
            ),
        ])
        .handlers
        .into_iter()
        .filter(|handler| handler.disabled_by.is_none())
        .map(|handler| handler.command)
        .collect::<Vec<_>>()
    };
    assert_eq!(running(false, true), ["user.json"]);
    assert_eq!(running(true, false), ["local.json"]);
    assert!(running(true, true) == Vec::<String>::new());
}

#[test]
fn cached_config_tracks_created_changed_invalid_and_removed_files() {
    use super::{HookConfigCache, HookConfigPaths, HookIssue, HookScope};
    let dir = tempfile::tempdir().unwrap();
    let paths = HookConfigPaths {
        user_data_dir: dir.path().to_owned(),
        user_root: None,
        scope: HookScope::Host {
            cwd: dir.path().to_owned(),
        },
    };
    let file = dir.path().join("hooks.json");
    let cache = std::sync::Mutex::new(HookConfigCache::default());
    assert!(HookConfigCache::load(&cache, &paths).handlers.is_empty());
    assert!(HookConfigCache::load(&cache, &paths).handlers.is_empty());
    std::fs::write(
        &file,
        r#"{"hooks":{"PreToolUse":[{"hooks":[{"type":"command","command":"true"}]}]}}"#,
    )
    .unwrap();
    assert_eq!(
        HookConfigCache::load(&cache, &paths).handlers[0].command,
        "true"
    );
    std::fs::write(
        &file,
        r#"{"hooks":{"PreToolUse":[{"hooks":[{"type":"command","command":"false"}]}]}}"#,
    )
    .unwrap();
    assert_eq!(
        HookConfigCache::load(&cache, &paths).handlers[0].command,
        "false"
    );
    std::fs::write(&file, "invalid").unwrap();
    assert_eq!(
        HookConfigCache::load(&cache, &paths).diagnostics[0].issue,
        HookIssue::InvalidJson
    );
    std::fs::remove_file(file).unwrap();
    assert!(HookConfigCache::load(&cache, &paths).diagnostics.is_empty());
}
