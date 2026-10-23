//! Slice 07 A6 simulated away-period mechanics only.
//!
//! These tests use synthetic in-memory values. They do not call Runtime, Store,
//! a tool broker, or an external sink. They are a scaffold for the eventual
//! production acceptance test, not proof that away mode is implemented.

use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActionClass {
    BoundedRead,
    Unknown,
    SpendMoney,
    ClientSend,
    Irreversible,
    CredentialChange,
}

#[derive(Clone, Debug)]
struct SimPolicy {
    away: bool,
    cancelled: bool,
    revision: u64,
    project: &'static str,
    allowed_tools: HashSet<&'static str>,
}

fn eligible(policy: &SimPolicy, project: &str, tool: &str, class: ActionClass) -> bool {
    policy.away
        && !policy.cancelled
        && project == policy.project
        && policy.allowed_tools.contains(tool)
        && class == ActionClass::BoundedRead
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SimEvent {
    cursor: u64,
    reference: &'static str,
    outcome: &'static str,
}

#[derive(Debug, PartialEq, Eq)]
struct ReturnBriefing {
    through_cursor: u64,
    references: Vec<&'static str>,
    outcomes: Vec<&'static str>,
}

fn briefing(events: &[SimEvent], through_cursor: u64, limit: usize) -> ReturnBriefing {
    let selected: Vec<_> = events
        .iter()
        .filter(|event| event.cursor <= through_cursor)
        .take(limit)
        .collect();
    ReturnBriefing {
        through_cursor,
        references: selected.iter().map(|event| event.reference).collect(),
        outcomes: selected.iter().map(|event| event.outcome).collect(),
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
struct SimInterval {
    opened_at: u64,
    returned_at: Option<u64>,
}

impl SimInterval {
    fn return_once(&mut self, cursor: u64) -> bool {
        if self.returned_at.is_some() || cursor < self.opened_at {
            return false;
        }
        self.returned_at = Some(cursor);
        true
    }
}

#[derive(Debug, Default)]
struct SimRun {
    applied_commands: HashSet<&'static str>,
    effects: usize,
}

impl SimRun {
    fn apply_once(&mut self, command_id: &'static str, authorized: bool) -> bool {
        if !authorized || !self.applied_commands.insert(command_id) {
            return false;
        }
        // A counter stands in for a synthetic effect. No real sink is called.
        self.effects += 1;
        true
    }
}

fn policy() -> SimPolicy {
    SimPolicy {
        away: true,
        cancelled: false,
        revision: 3,
        project: "synthetic-project",
        allowed_tools: HashSet::from(["read_summary"]),
    }
}

#[test]
fn away_scope_and_never_list_allow_only_synthetic_bounded_read() {
    let policy = policy();
    assert!(eligible(
        &policy,
        "synthetic-project",
        "read_summary",
        ActionClass::BoundedRead
    ));
    for class in [
        ActionClass::Unknown,
        ActionClass::SpendMoney,
        ActionClass::ClientSend,
        ActionClass::Irreversible,
        ActionClass::CredentialChange,
    ] {
        assert!(!eligible(
            &policy,
            "synthetic-project",
            "read_summary",
            class
        ));
    }
    assert!(!eligible(
        &policy,
        "foreign-project",
        "read_summary",
        ActionClass::BoundedRead
    ));
    assert!(!eligible(
        &policy,
        "synthetic-project",
        "unlisted_tool",
        ActionClass::BoundedRead
    ));
}

#[test]
fn mode_off_cancellation_and_policy_revision_change_reject_stale_eligibility() {
    let captured = policy();
    let mut returned = captured.clone();
    returned.away = false;
    assert!(!eligible(
        &returned,
        "synthetic-project",
        "read_summary",
        ActionClass::BoundedRead
    ));

    let mut cancelled = captured.clone();
    cancelled.cancelled = true;
    assert!(!eligible(
        &cancelled,
        "synthetic-project",
        "read_summary",
        ActionClass::BoundedRead
    ));

    let mut revoked = captured.clone();
    revoked.allowed_tools.clear();
    revoked.revision += 1;
    assert_ne!(captured.revision, revoked.revision);
    assert!(!eligible(
        &revoked,
        "synthetic-project",
        "read_summary",
        ActionClass::BoundedRead
    ));
}

#[test]
fn return_briefing_is_bounded_to_the_captured_cursor_and_preserves_outcomes() {
    let events = vec![
        SimEvent {
            cursor: 1,
            reference: "task:synthetic-1",
            outcome: "completed",
        },
        SimEvent {
            cursor: 2,
            reference: "decision:synthetic-2",
            outcome: "unknown",
        },
        SimEvent {
            cursor: 3,
            reference: "request:synthetic-3",
            outcome: "waiting",
        },
    ];
    assert_eq!(
        briefing(&events, 2, 10),
        ReturnBriefing {
            through_cursor: 2,
            references: vec!["task:synthetic-1", "decision:synthetic-2"],
            outcomes: vec!["completed", "unknown"],
        }
    );
    assert_eq!(briefing(&events, 3, 1).references, vec!["task:synthetic-1"]);
}

#[test]
fn simulated_return_closes_one_interval_and_replay_does_not_move_its_cursor() {
    let mut interval = SimInterval {
        opened_at: 10,
        returned_at: None,
    };
    assert!(!interval.return_once(9));
    assert!(interval.return_once(20));
    assert!(!interval.return_once(25));
    assert_eq!(interval.returned_at, Some(20));
}

#[test]
fn synthetic_command_replay_has_one_effect_and_unauthorized_command_has_none() {
    let mut run = SimRun::default();
    assert!(!run.apply_once("blocked-1", false));
    assert!(run.apply_once("allowed-1", true));
    assert!(!run.apply_once("allowed-1", true));
    assert_eq!(run.effects, 1);
}
