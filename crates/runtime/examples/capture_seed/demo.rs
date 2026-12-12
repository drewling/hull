//! A believable shop-checkout project for product captures: named seats, a Builder conversation
//! with real tool steps, and an Inbox of questions opened over the last few hours.

use super::{set_presence, text_message};
use hull_core::{
    Actor, AttemptId, BlockedWorkContext, ContentBlock, DecisionId, DecisionOption,
    DecisionOptionId, DecisionOrigin, DecisionQuestionKind, DecisionRequest, DecisionResponseKind,
    DecisionRevision, DecisionState, DecisionUrgency, Message, MessageId, PresenceMode, ProjectId,
    Role, RunId, RunState, Scope, SeatId, TaskId, Timestamp, ToolCall, ToolCallId, ToolOutcome,
    ToolResult,
};
use hull_runtime::{Runtime, ShutdownMode};
use hull_store::{CreateDecisionInput, Store};
use std::path::Path;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const SEATS: &[(&str, &str)] = &[
    ("Builder", "implementer"),
    ("Reviewer", "reviewer"),
    ("Designer", "designer"),
    ("Researcher", "researcher"),
];

/// (asker, minutes ago, context, question, options). Newest first.
const QUESTIONS: &[(&str, i64, &str, &str, &[&str])] = &[
    (
        "Reviewer",
        4,
        "Release 2.4.1 is staged and waiting on this.",
        "Ship the retry fix in 2.4.1, or hold it for the webhook change?",
        &["Ship 2.4.1 now", "Hold for the webhook change"],
    ),
    (
        "Builder",
        12,
        "Both options pass the new retry test. They differ in how long a retried charge stays safe.",
        "How long should idempotency keys live?",
        &["24 hours", "Until the order closes"],
    ),
    (
        "Designer",
        41,
        "The mocks for the cart page are ready for review once this is settled.",
        "Which empty state should the cart show?",
        &["Illustration with a link to the shop", "Plain text only"],
    ),
    (
        "Researcher",
        68,
        "Both support Apple Pay. Adyen quotes lower fees at your volume; Stripe is already integrated.",
        "Which payment provider should we trial for Apple Pay?",
        &["Stripe", "Adyen"],
    ),
    (
        "Reviewer",
        95,
        "It failed 3 of the last 40 runs, always on the postcode field.",
        "Block the release on the slow address-form test?",
        &["Block the release", "Mark it flaky and ship"],
    ),
    (
        "Designer",
        150,
        "Sticky keeps the total in view but covers 18% of a small phone screen.",
        "Keep the order summary sticky on mobile?",
        &["Sticky", "Scrolls with the page"],
    ),
    (
        "Builder",
        210,
        "Roughly 1,200 saved carts exist today. Migrating later means keeping both formats for a release.",
        "Migrate saved carts in this release or the next?",
        &["This release", "Next release"],
    ),
];

const BUILDER_TASK: &str = "Stop double charges when a payment retries";

pub(super) async fn seed(
    runtime: &Runtime,
    root: &Path,
    project: ProjectId,
    away: bool,
) -> Result<String> {
    let mut seats = Vec::new();
    for (name, role) in SEATS {
        let seat = SeatId::new();
        runtime
            .create_seat(project, seat, (*name).into(), (*role).into())
            .await?;
        seats.push((*name, seat));
    }
    runtime.shutdown(ShutdownMode::Drain).await?;
    let store = Store::open(root.join("hull.sqlite"))?;
    let seat = |name: &str| seats.iter().find(|(n, _)| *n == name).map(|(_, s)| *s);
    let builder = seat("Builder").ok_or("missing Builder")?;
    let task = TaskId::new();
    store.create_task(project, task, BUILDER_TASK, builder)?;
    seed_builder_run(&store, project, builder, task)?;

    let interval = away
        .then(|| set_presence(&store, PresenceMode::Away, None))
        .transpose()?;
    for (asker, minutes, context, question, options) in QUESTIONS {
        let asker = seat(asker).ok_or("missing asker")?;
        let created_at =
            Timestamp::from_utc(jiff::Timestamp::now() - jiff::SignedDuration::from_mins(*minutes))
                .ok_or("question time is out of range")?;
        store.create_decision(CreateDecisionInput {
            actor: Actor::Seat(asker),
            owner: asker,
            request: DecisionRequest {
                id: DecisionId::new(),
                revision: DecisionRevision::FIRST,
                scope: hull_core::DecisionScope::Project(Scope::new(project, None, None)?),
                created_at,
                origin: DecisionOrigin {
                    task: None,
                    requester: asker,
                },
                state: DecisionState::Open,
                urgency: DecisionUrgency::Normal,
                blocked: BlockedWorkContext {
                    items: Vec::new(),
                    summary: (*context).into(),
                },
                question_kind: DecisionQuestionKind::Choose,
                question: (*question).into(),
                response_options: options
                    .iter()
                    .map(|label| DecisionOption {
                        id: DecisionOptionId::new(),
                        response: DecisionResponseKind::Choose,
                        label: (*label).into(),
                        constraints: Vec::new(),
                    })
                    .collect(),
                evidence: Vec::new(),
                proposal: None,
                review_links: Vec::new(),
            },
        })?;
    }
    if let Some(interval) = interval {
        set_presence(&store, PresenceMode::Present, Some(interval))?;
        // Questions that arrived while away look as they do live: opened at their own time, triaged
        // and ready, inside an interval that began before the first of them.
        let started = jiff::Timestamp::now() - jiff::SignedDuration::from_hours(4);
        let connection = rusqlite::Connection::open(root.join("hull.sqlite"))?;
        connection.execute(
            "UPDATE decisions SET away_triage_json='{\"state\":\"ready\"}'",
            [],
        )?;
        connection.execute(
            "UPDATE activity SET at=(SELECT created_at FROM decisions WHERE decision_id=activity.ref_id) WHERE kind='decision_opened'",
            [],
        )?;
        connection.execute(
            "UPDATE away_intervals SET started_at=?1 WHERE id=?2",
            rusqlite::params![started.to_string(), interval.to_string()],
        )?;
    }
    Ok(format!("seeded the demo project in {}", root.display()))
}

fn tool(
    store: &Store,
    run: RunId,
    name: &str,
    arguments: serde_json::Value,
    result: &str,
) -> Result<()> {
    let call = ToolCall::new(ToolCallId::new(), name, arguments)?;
    let id = call.id();
    store.append_transcript(
        run,
        AttemptId::FIRST,
        &Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::ToolCall(call)],
        ),
    )?;
    store.append_transcript(
        run,
        AttemptId::FIRST,
        &Message::new(
            MessageId::new(),
            Role::Tool,
            vec![ContentBlock::ToolResult(ToolResult::new(
                id,
                ToolOutcome::Success {
                    content: vec![ContentBlock::Text {
                        text: result.into(),
                    }],
                },
            ))],
        ),
    )?;
    Ok(())
}

fn seed_builder_run(store: &Store, project: ProjectId, seat: SeatId, task: TaskId) -> Result<()> {
    let run = RunId::new();
    store.begin_run(&hull_store::NewRun {
        id: run,
        target: hull_core::RunTarget::Project { project, task },
        seat,
        route_id: "route".to_owned(),
        model: "model".to_owned(),
    })?;
    let say = |role, text: &str| {
        store.append_transcript(run, AttemptId::FIRST, &text_message(role, text))
    };
    say(
        Role::User,
        "Customers on flaky connections are being charged twice when a payment retries. Make retries safe, and add a test that proves it.",
    )?;
    say(
        Role::Assistant,
        "I'll start with how the charge request is built and retried.",
    )?;
    tool(
        store,
        run,
        "project.read_file",
        serde_json::json!({"path": "src/payments/charge.rs"}),
        "pub async fn charge(order: &Order) -> Result<Receipt> {\n    retry(3, || client.post(\"/charges\").json(&order.charge_body()).send()).await\n}",
    )?;
    say(
        Role::Assistant,
        "Each retry sends a brand new request, so the processor treats every attempt as a separate charge. I'll derive one idempotency key per order attempt and send it on every retry.",
    )?;
    tool(
        store,
        run,
        "project.edit",
        serde_json::json!({"path": "src/payments/charge.rs"}),
        "Edited src/payments/charge.rs (+9 -2).",
    )?;
    tool(
        store,
        run,
        "project.write_file",
        serde_json::json!({"path": "tests/charge_retry.rs"}),
        "Wrote tests/charge_retry.rs (31 lines).",
    )?;
    say(
        Role::Assistant,
        "The fix is in. `charge_retry_does_not_double_bill` drops the first response, retries, and checks the processor saw one charge.\n\nOne decision is yours: how long an idempotency key should stay valid. I've put it in your Inbox with the trade-offs, and Reviewer is asking about the 2.4.1 release.",
    )?;
    store.finish_run(run, RunState::Completed, seat, None)?;
    Ok(())
}
