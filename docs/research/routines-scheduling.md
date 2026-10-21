# Routines and scheduling

Checked 2026-10-21 UTC for GOAL.md requirement 7. Build in slice 05, not foundation scaffolding. One-off and recurring work must stay project-scoped and need not belong to a mission.

## Current OSS examples

| Example | Verified evidence, date and licence | Useful boundary |
|---|---|---|
| [tokio-cron-scheduler](https://github.com/mvniekerk/tokio-cron-scheduler/tree/ee987dd3917fbde8130bd05d6649897dde87523c) | [README](https://github.com/mvniekerk/tokio-cron-scheduler/blob/ee987dd3917fbde8130bd05d6649897dde87523c/README.md), commit 2025-10-28, fetched 2026-10-21. Pinned [Cargo.toml](https://github.com/mvniekerk/tokio-cron-scheduler/blob/ee987dd3917fbde8130bd05d6649897dde87523c/Cargo.toml#L12) lists `MIT/Apache-2.0`, and both [LICENSE-MIT](https://github.com/mvniekerk/tokio-cron-scheduler/blob/ee987dd3917fbde8130bd05d6649897dde87523c/LICENSE-MIT) and [LICENSE-APACHE](https://github.com/mvniekerk/tokio-cron-scheduler/blob/ee987dd3917fbde8130bd05d6649897dde87523c/LICENSE-APACHE) are present; GitHub's repository classifier reports Apache-2.0. | Cron, timezone-aware constructors, one-shot/repeated jobs and custom stores. Default storage is volatile. Built-in persistent stores use PostgreSQL/NATS, not an automatic SQLite solution. Its last default-branch commit is older than the other examples. |
| [Apalis](https://github.com/apalis-dev/apalis/tree/b3055bd4f30cd82ac17fa7eedd0d31e5fdcd99d5) | [README](https://github.com/apalis-dev/apalis/blob/b3055bd4f30cd82ac17fa7eedd0d31e5fdcd99d5/apalis/README.md), commit 2026-10-12, MIT. Repository moved from geofmureithi to apalis-dev. | Workers, scheduling, retries, middleware and storage backends including SQLite. Study durable dispatch, but do not bring in distributed brokers or its optional dashboard for a local app. Companion-crate releases/licences need checking if selected. |
| [Goose scheduler](https://github.com/aaif-goose/goose/blob/7143dddf732be1b259f2fde83f225b44d10caf71/crates/goose/src/scheduler/full.rs) | Commit 2026-10-21, Apache-2.0. | Agent recipes become scheduled sessions, with pause/run-now/cancellation and stored job status. Uses tokio-cron-scheduler and JSON job persistence. Adapt UX/agent dispatch, not its non-transactional file write as Hull's durability contract. |

Goose's [schedule security tests](https://github.com/aaif-goose/goose/blob/7143dddf732be1b259f2fde83f225b44d10caf71/crates/goose/tests/schedule_tool_security.rs) independently illustrate risks in scheduled recipe imports: malformed values must not leak secrets into errors, FIFO paths must not hang validation, and user-only conversation content must not be exposed to the agent.

Local OpenRig `3ac28646a169e7afe0fc2f92053b352fe7010475`, Apache-2.0, inspected under `/Users/light/Documents/GitHub/openrig`: `packages/daemon/src/domain/watchdog-scheduler.ts:35,69,151` separates wake cadence from policy invocation. `policies/idle-gate-qitem.ts:1-21` combines actionable work with an independent activity oracle and never treats unknown as idle. Port this distinction, not TypeScript timers or terminal message transport. jcode's `crates/jcode-app-core/src/ambient/scheduler.rs:1-4` is adaptive ambient usage scheduling, not a general durable routine scheduler.

## Recommendation

**Inference from Apalis durable workers and Goose's agent scheduler:** make a routine a durable work producer, not a detached closure. Minimal record: project, target seat/pod, work specification, optional mission/slice, schedule, IANA timezone, enabled state, next due time and explicit missed-run/overlap policy. A one-off is the same dispatch path with a single due time. Keep the timer and work queue in one runtime, not separate products.

**Inference from tokio-cron-scheduler's timezone API and Goose's persistence limitations:** use an existing parser/next-occurrence implementation but keep scheduling truth in Hull's transactional store. Do not persist closures. Atomically create a run with unique `(routine_id, scheduled_for)` and advance next due. Claim via a recoverable lease, wake the correct dormant seat, then send through the ordinary work lifecycle. Delivery is at-least-once with deduplicated runs, not exactly-once external effects. Use the effect reconciliation contract in persistence research.

Hull policy proposal: one active run per routine by default, visible coalescing of missed occurrences after sleep, no surprise replay storm. Make catch-up versus skip explicit for each routine. UTC timestamps plus an IANA zone preserve intent across DST and travel. Display ambiguous/nonexistent DST handling rather than silently choosing. Deleting a seat/project or losing credentials must produce a visible unresolved run, not drop work.

Results route to the decision inbox when action is required and the return briefing otherwise. Track scheduled/delivered/started/finished times, retries, chosen seat and durable result references. Changing a routine does not mutate the historical run that produced an earlier result. No routine may bypass action policy because it runs unattended.

## UI evidence

[Snowflake schedule a notebook task](https://mobbin.com/screens/e6095f0b-0414-4032-a454-9cd3b351edb9), Mobbin searched and high-resolution image inspected 2026-10-21: name, owner role, execution location, weekly/day/time/timezone controls, advanced settings and a plain-language schedule summary before Create. Adapt explicit ownership, location and timezone. Hull adds next-run preview, missed-run/overlap controls, pause and run history. These added states are not verified Snowflake features. Mobbin is reference, not an OSS asset licence.

## Proof targets and remaining decision

Use a fake clock plus real restart tests: due while dormant, app sleep/resume, DST gap/fold, timezone change, duplicate wake, crash after run insertion, overlapping run, deleted target and denied action. A native helper or launch-at-login can keep a scheduler available after the UI closes, but a sleeping/powered-off laptop cannot be assumed to execute work. Resolve close-window versus Quit semantics in slice 02/05. No cron/worker dependency is selected or performance-tested by this report.
