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

pub async fn answered_host_wake(runtime: &Runtime) -> hull_core::WakeIntent {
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
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    let context = DecisionReadContext::for_local_user_including_host(vec![]);
    let page = runtime
        .decision_inbox_page(&context, DecisionInboxFilter::WaitingOnYou, None, 10)
        .await
        .unwrap();
    let decision = &page.decisions[0];
    let option = &decision.request.response_options[0];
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
        .await
        .unwrap();
    runtime
        .pending_host_wakes_due_page(Timestamp::now(), None, 10)
        .await
        .unwrap()
        .wakes
        .remove(0)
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
