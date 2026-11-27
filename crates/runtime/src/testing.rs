//! Scripted providers and helpers for observing durable run admission in tests.

pub use crate::read_admission::{foreground_read_count, has_cancellable_operations};
pub use crate::wake_scan::{
    ScanOutcome, defer_host_dispatch_error, handle_dispatch_error, scan_due_wakes,
};
pub use hull_providers::testing::*;

use crate::{
    DecisionInboxFilter, DecisionReadContext, DeliverSeatMessageInput, RouteId,
    SeatMessageExecution,
};
use crate::{RunChange, Runtime, RuntimeChange};
use hull_core::{
    Actor, AnswerDecisionInput, AnswerOrigin, CommandId, ContentBlock, DecisionAnswer,
    DecisionResponsePayload, DecisionValue, Message, MessageId, Role, RunId, RunState, SeatId,
    Timestamp, WakeId,
};
use tokio::sync::broadcast::{
    Receiver,
    error::{RecvError, TryRecvError},
};

pub struct RunStarts(Receiver<RuntimeChange>);

impl RunStarts {
    pub async fn recv(&mut self) -> Result<RunChange, RecvError> {
        loop {
            if let RuntimeChange::Run(run) = self.0.recv().await?
                && run.state == Some(RunState::Running)
            {
                return Ok(run);
            }
        }
    }

    pub fn try_recv(&mut self) -> Result<RunChange, TryRecvError> {
        loop {
            if let RuntimeChange::Run(run) = self.0.try_recv()?
                && run.state == Some(RunState::Running)
            {
                return Ok(run);
            }
        }
    }
}

#[must_use]
pub fn run_starts(runtime: &Runtime) -> RunStarts {
    RunStarts(runtime.subscribe_changes())
}

/// Asks and answers the scripted host question, returning its pending continuation.
///
/// # Errors
/// Returns an error if a Runtime operation fails or the expected question, option, or wake is absent.
pub async fn answered_host_wake(
    runtime: &Runtime,
) -> Result<hull_core::WakeIntent, Box<dyn std::error::Error + Send + Sync>> {
    runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                seat: SeatId::HULL_LEAD,
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Ask me".into(),
                    }],
                ),
                execution: SeatMessageExecution {
                    run: RunId::new(),
                    work: None,
                    route: RouteId::from("host-wake-test"),
                    max_output_tokens: None,
                },
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await?
        .wait_for_completion()
        .await?;
    let context = DecisionReadContext::for_local_user_including_host(vec![]);
    let page = runtime
        .decision_inbox_page(&context, DecisionInboxFilter::WaitingOnYou, None, 10)
        .await?;
    let decision = page.decisions.first().ok_or("expected a host question")?;
    let option = decision
        .request
        .response_options
        .first()
        .ok_or("expected a host answer option")?;
    runtime
        .answer_decision(AnswerDecisionInput {
            answer: DecisionAnswer {
                decision: decision.request.id,
                command: CommandId::new(),
                actor: Actor::User,
                origin: AnswerOrigin::Manual,
                selected_option: option.id,
                payload: DecisionResponsePayload::Choose {
                    value: DecisionValue::Text(option.label.clone()),
                },
                proposal: None,
                note: None,
            },
            owner: None,
            continuation_wake: Some(WakeId::new()),
        })
        .await?;
    runtime
        .pending_host_wakes_due_page(Timestamp::now(), None, 10)
        .await?
        .wakes
        .into_iter()
        .next()
        .ok_or_else(|| "expected a host continuation wake".into())
}

/// Seeds Inbox states that the successful `ask_user` tool cannot produce.
/// Call before opening Runtime; the scratch writer is dropped before this returns.
///
/// # Errors
/// Returns an error if the scratch database cannot be opened or a seed operation fails.
pub fn seed_inbox_questions(
    root: &tempfile::TempDir,
    projects: &[(hull_core::ProjectId, &str, &std::path::Path)],
    seats: &[(hull_core::ProjectId, SeatId, &str)],
    requests: impl IntoIterator<Item = hull_core::DecisionRequest>,
    advance_to_user: bool,
) -> Result<(), crate::RuntimeError> {
    let store = hull_store::Store::open(root.path().join("hull.sqlite"))
        .map_err(crate::RuntimeError::from_store)?;
    for &(project, name, path) in projects {
        store
            .create_project(project, name, path)
            .map_err(crate::RuntimeError::from_store)?;
    }
    for &(project, seat, name) in seats {
        store
            .create_seat(project, seat, name, "worker")
            .map_err(crate::RuntimeError::from_store)?;
    }
    for request in requests {
        let decision = request.id;
        let owner = request.origin.requester;
        let actor = Actor::Seat(owner);
        store
            .create_decision(hull_core::CreateDecisionInput {
                actor,
                owner,
                request,
            })
            .map_err(crate::RuntimeError::from_store)?;
        if advance_to_user {
            store
                .advance_decision_route(hull_core::AdvanceDecisionRouteInput {
                    decision,
                    expected_revision: hull_core::DecisionRevision::FIRST,
                    actor,
                    owner: Some(owner),
                    user_override_reason: None,
                })
                .map_err(crate::RuntimeError::from_store)?;
        }
    }
    Ok(())
}

pub fn scripted_question() -> Turn {
    tool_calls_turn(&[(
        "question",
        "project.ask_user",
        serde_json::json!({
            "question": "Continue?", "options": ["Yes", "No"]
        }),
    )])
}
