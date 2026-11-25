use super::{ToolActivityPhase, ToolActivityRegistry};
use hull_core::{AttemptId, RunId, ToolCallId};
use std::sync::Arc;

#[test]
fn descriptions_are_fixed_and_unknown_names_are_redacted() {
    assert_eq!(
        super::description("project.list_active_work"),
        Some("Checking active work")
    );
    assert_eq!(
        super::description("project.read_file"),
        Some("Reading a file")
    );
    for name in [
        "",
        "mcp__private_server__private_tool",
        "project.read_file /private/secret",
        "project.read_file\nsecret",
    ] {
        assert_eq!(super::description(name), None);
    }
}

#[test]
fn overlapping_calls_have_generic_descriptions_until_one_remains() {
    let registry = Arc::new(ToolActivityRegistry::default());
    let run = RunId::new();
    let attempt = AttemptId::FIRST;
    let subscription = registry.prepare(run).expect("new run observer");
    assert_eq!(subscription.snapshot().phase, ToolActivityPhase::Pending);
    assert_eq!(subscription.snapshot().active_call_count, 0);

    let first_call = ToolCallId::new();
    let second_call = ToolCallId::new();
    let first = registry
        .begin(run, attempt, first_call, Some("Reading a file".into()))
        .expect("first call");
    assert_eq!(
        subscription.snapshot().description.as_deref(),
        Some("Reading a file")
    );
    let second = registry
        .begin(run, attempt, second_call, Some("Sending a message".into()))
        .expect("second call");
    assert_eq!(subscription.snapshot().active_call_count, 2);
    assert_eq!(
        subscription.snapshot().description,
        None,
        "overlap is generic"
    );
    drop(first);
    assert_eq!(subscription.snapshot().active_call_count, 1);
    assert_eq!(
        subscription.snapshot().description.as_deref(),
        Some("Sending a message")
    );
    drop(second);
    assert_eq!(subscription.snapshot().active_call_count, 0);
    assert_eq!(subscription.snapshot().description, None);
}

#[test]
fn attempt_change_and_terminal_clear_the_activity_description() {
    let registry = Arc::new(ToolActivityRegistry::default());
    let run = RunId::new();
    let subscription = registry.prepare(run).expect("new run observer");
    let next_attempt = AttemptId::FIRST.next().unwrap();
    let next_call = ToolCallId::new();
    let sequence_before_attempt = subscription.snapshot().sequence;
    let next = registry
        .begin(run, next_attempt, next_call, None)
        .expect("fallback attempt call");
    let reset = subscription.snapshot();
    assert_eq!(reset.attempt, next_attempt);
    assert_eq!(reset.phase, ToolActivityPhase::Active);
    assert_eq!(reset.active_call_count, 1);
    assert_eq!(
        reset.sequence,
        sequence_before_attempt + 2,
        "attempt change publishes Pending then Active"
    );

    drop(next);
    assert_eq!(subscription.snapshot().phase, ToolActivityPhase::Pending);
    let final_attempt = next_attempt.next().unwrap();
    registry.set_attempt(run, final_attempt);
    let transitioned = subscription.snapshot();
    assert_eq!(transitioned.attempt, final_attempt);
    assert_eq!(transitioned.phase, ToolActivityPhase::Pending);
    assert_eq!(transitioned.active_call_count, 0);
    registry.finish(run);
    let finished = subscription.snapshot();
    assert_eq!(finished.phase, ToolActivityPhase::Finished);
    assert_eq!(finished.active_call_count, 0);
    assert!(
        registry
            .begin(run, next_attempt, ToolCallId::new(), None)
            .is_none()
    );
}
