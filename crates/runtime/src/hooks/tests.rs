use super::{
    BeforeDispatchDecision, post_tool_use_feedback, pre_tool_use_decision, redact_hook_outcome,
    redact_sensitive_text, session_start_context, stop_decision, user_prompt_submit_decision,
};
use hull_core::{ContentBlock, ToolOutcome};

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
        "[redacted sensitive hook output]"
    );
    let framed_output = "stdout:\n{}\nstderr:\n";
    assert_eq!(redact_sensitive_text(framed_output), framed_output);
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
            reason: "tool policy".into()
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
