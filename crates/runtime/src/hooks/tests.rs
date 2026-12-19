use super::{
    BeforeDispatchDecision, HookResult, post_tool_use_feedback, pre_tool_use_decision,
    redact_hook_outcome, redact_sensitive_text, session_start_context, stop_decision,
    user_prompt_submit_decision,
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
    assert!(session_start_context(&result(0, "not json")).is_err());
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
    let stop = result(
        2,
        r#"{"hookSpecificOutput":{"hookEventName":"Stop","decision":"continue","reason":"Finish the test."}}"#,
    );
    assert_eq!(
        stop_decision(&stop).unwrap(),
        super::StopDecision::Continue {
            reason: "Finish the test.".into()
        }
    );
    assert!(stop_decision(&result(2, "{}")).is_err());
    assert!(
        stop_decision(&result(
            2,
            r#"{"hookSpecificOutput":{"hookEventName":"Stop","decision":"continue"}}"#
        ))
        .is_err()
    );
    assert_eq!(
        redact_sensitive_text("safe output\nOPENAI_API_KEY=secret-value"),
        "[redacted sensitive hook output]"
    );
    let redacted = redact_hook_outcome(ToolOutcome::Error {
        code: "process_exit_2".into(),
        message: "blocked\nAPI_KEY=private".into(),
    });
    assert!(
        matches!(redacted, ToolOutcome::Error { message, .. } if message.contains("[redacted sensitive hook output]"))
    );
}

#[test]
fn matcher_selection_and_diagnostics_share_event_rules() {
    use super::{HookEvent, HookIssue, HookSource, load_hook_files};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hooks.json");
    let group = |matcher: &str| serde_json::json!({"matcher": matcher, "hooks": [{"type":"command", "command":"true"}]});
    let config = serde_json::json!({"hooks": {
        "PreToolUse": [group("list_*"), group("*"), group("project.read"), group("list_*")],
        "PostToolUse": [group("project.*")],
        "SessionStart": [group("resume"), group("other"), group("*"), group("startup|resume")],
        "PreCompact": [group("auto"), group("manual")],
        "Stop": [group("other"), group("*")],
        "UserPromptSubmit": [group("other"), {"hooks": [{"type":"command", "command":"true"}]}]
    }});
    std::fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
    let loaded = load_hook_files(vec![(HookSource::UserHooks, path)]);
    assert_eq!(
        loaded
            .diagnostics
            .iter()
            .filter(|d| d.issue == HookIssue::UnsupportedMatcher)
            .count(),
        5
    );
    assert_eq!(loaded.handlers.len(), 9);
    assert_eq!(loaded.handlers[0].skipped_duplicates.len(), 1);
    let matches = |event, value| {
        loaded
            .handlers
            .iter()
            .filter(|h| h.matches(event, Some(value)))
            .count()
    };
    assert_eq!(matches(HookEvent::PreToolUse, "list_projects"), 2);
    assert_eq!(matches(HookEvent::PreToolUse, "project.read"), 2);
    assert_eq!(matches(HookEvent::PostToolUse, "project.ask_user"), 1);
    assert_eq!(matches(HookEvent::SessionStart, "startup"), 1);
    assert_eq!(matches(HookEvent::SessionStart, "resume"), 2);
    assert_eq!(matches(HookEvent::PreCompact, "auto"), 1);
    for event in [HookEvent::UserPromptSubmit, HookEvent::Stop] {
        assert_eq!(
            loaded
                .handlers
                .iter()
                .filter(|h| h.matches(event, None))
                .count(),
            1
        );
    }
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
    let mut cache = HookConfigCache::default();
    assert!(cache.load(&paths).handlers.is_empty());
    assert!(cache.load(&paths).handlers.is_empty());
    std::fs::write(
        &file,
        r#"{"hooks":{"PreToolUse":[{"hooks":[{"type":"command","command":"true"}]}]}}"#,
    )
    .unwrap();
    assert_eq!(cache.load(&paths).handlers[0].command, "true");
    std::fs::write(
        &file,
        r#"{"hooks":{"PreToolUse":[{"hooks":[{"type":"command","command":"false"}]}]}}"#,
    )
    .unwrap();
    assert_eq!(cache.load(&paths).handlers[0].command, "false");
    std::fs::write(&file, "invalid").unwrap();
    assert_eq!(
        cache.load(&paths).diagnostics[0].issue,
        HookIssue::InvalidJson
    );
    std::fs::remove_file(file).unwrap();
    assert!(cache.load(&paths).diagnostics.is_empty());
}
