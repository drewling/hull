# Slice 05 W5a-c native acceptance plan

**Plan item:** 05-doing-the-work/W5a-W5c
**Status:** acceptance plan only. No W5 native acceptance is claimed.
**Source basis:** `missions/hull-v1/slices/05-doing-the-work/SPEC.md` and `PLAN.md` at `4c2c46786807e49f0d7dbf0f2a18dc2c738e15d9`; the SPEC and PLAN remain authoritative if this matrix conflicts with them.

## Entry gates and evidence rules

W5 is serial: W5a follows accepted W3a/W4, W5b follows W5a and W3b, and W5c follows W5b and W3c. Before each native pass, record the exact merged candidate SHA, app build/profile, macOS version, hardware, screen size, appearance/accessibility settings, and the command used to launch the real app. Use real SQLite-backed public Runtime workflows and real native views. Do not substitute fixtures, screenshots, support-contract tests, or mock UI state for the production path. Any deterministic test clock/provider only controls time or external response at the documented boundary. No new queue, scheduler, notification service, or authority path is introduced by these checks.

For each scenario, retain a redacted observation table keyed by scenario and command/event/receipt IDs where available. Record actual visible state and durable state separately. Never include credentials, private task text, hidden model reasoning, or notification preview content. A blocked dependency is recorded as blocked, not skipped-and-passed. This document defines future checks and is not evidence that any have run.

## W5a: native work capture and routing

Run in the release app using keyboard only, then repeat the critical route in the normal pointer flow. Use a project with authorized lead and member seats created through public paths.

| Scenario | Inputs and action | Required observation | Negative/failure boundary |
|---|---|---|---|
| Project-only ad-hoc task | Open Work composer from the palette, choose project, leave mission/slice unset, enter outcome and observable done condition, select an authorized target, save, then complete through normal Runtime/F5 flow. | Composer makes project and target explicit; task and obligation appear once under the selected project; completion/result evidence and acceptance remain distinct; focus returns to a useful destination. | Cancel before save leaves no task/obligation/event; missing/unauthorized target is explained and does not silently choose a seat. |
| Mission/slice-bound work | Create/select a mission and matching slice, capture work, route to an authorized seat, hand off to a successor, complete with evidence, and review. | Mission/slice relationship is visible and consistent with project; task identity survives handoff; source and successor history are attributable; accepted state requires explicit authorized review. | Cross-project mission/slice, deleted target, stale owner generation, duplicate submit, and stale revision each fail without creating an alternate chain leaf or losing the obligation. |
| Keyboard and focus behavior | Exercise palette open/close, field traversal, target picker, scope controls, save/cancel, and return focus without pointer. | Visible focus order, labels, selected scope/target and validation are understandable; IME/text editing works; no action fires twice. | Escape/cancel, focus loss, window close, and rapid repeated shortcut do not partially commit or create duplicate work. |
| Long and empty states | Empty project, no authorized seats, long project/task/mission/slice names, filtered list with no matches, loading/error/stale data. | Empty/error state explains recovery; full values remain discoverable; no truncation changes identity or scope. | No visual-only success when persistence failed; retry is idempotent. |

Acceptance requires a real native walkthrough plus the corresponding Store/Runtime event/receipt check on the same candidate. A screenshot alone does not prove routing, completion, or acceptance.

## W5b: unified decision inbox

Use two authorized projects, a requesting seat, lead, advisor route where configured, and the actual production decision/inbox API. Create a blocked decision with typed current response options and an optional requester-supplied proposal. Then exercise the app-wide inbox across list, focused detail, route, answer and continuation.

| Scenario | Inputs and action | Required observation | Negative/failure boundary |
|---|---|---|---|
| Escalation and detail | Route one blocked question seat → lead → advisor → user. Open Waiting on you, In progress elsewhere, and Answered views; inspect project filter and detail. | Original asker, route/hop/holder, blocked work/context, question, options and any requester-supplied suggestion are accurate. With no suggestion, show “No suggestion yet” and retain manual response. One inbox projects all authorized projects. | Missing lead/advisor is visible and recoverable, not a routing loop; foreign project/decision is absent; stale page/cursor does not silently show current state as historical. |
| One-tap typed answer | Choose an allowed current option, submit once, then verify exact obligation continuation via normal F5/Runtime path. Repeat with manual answer when proposal is absent. | UI binds answer to decision/current revision/actor/response and command identity. Receipt, answer event and continuation intent correspond; continuation targets only the matching obligation. | Free text/note cannot authorize tools or alter pinned action arguments; stale option/revision or changed authority rejects; answer != delivered != acknowledged != task accepted. |
| Duplicate and competing answers | Double-click, key-repeat, two windows, and race a second actor against first answer using deterministic synchronization at transaction boundary. | Exactly one authoritative first answer and continuation; replay returns the same receipt. Losing actor sees conflict/current state. | No duplicate wake/run/continuation, including after close/reopen or retry. |
| Held delivery and handback | Enable slice-04 human-control protection, answer while delivery is held, restart, hand back, and explicitly inspect/release via approved selected-delivery path. | Recorded answer and held/pending delivery are separately visible and durable. Handback does not flush old held input automatically. | Never paste into terminal or bypass held delivery; stale generation/request must be revalidated before release. |
| Notification/outbox | If local notification path is implemented, compare durable outbox event IDs with inbox projection; open a stale notification after decision revision changes. Deny OS notification permission and repeat. | Opening notification revalidates before an action; durable inbox remains usable when permission denied; generic lock-screen content and badge match accepted policy. | No remote transport/network sender; no question/project/asker details in default banner; duplicates, foreground banners, routine success, and each escalation hop do not create duplicate/noisy notifications. |

Record exact durable decision/revision/event/receipt/continuation identities separately from UI observations. Do not call a notification tap acceptance unless the real answer transaction and exact continuation are observed.

## W5c: routines and one-off schedules

Use public Routine/Occurrence/Runtime paths and a real local database. Use deterministic time for boundary logic, then one native real-timer pass with the app/coordinator awake. The lifecycle limitation is explicit: scheduling runs only while Hull’s coordinator is running and macOS is awake; no LaunchAgent or sleep/Quit execution is implied. Show this limitation adjacent to schedule status.

| Scenario | Inputs and action | Required observation | Negative/failure boundary |
|---|---|---|---|
| One-off and recurrence preview | Create one-off absolute instant, daily and weekly named-zone schedules with a concrete authorized target and immutable work/source revision. Preview before save. | Local civil time, zone, resolved instant/offset, next due, target, recurrence and missed-run policy are shown before save. One-off has no zone; recurrence uses validated zone data. | Invalid/missing zone, `Etc/Unknown`, invalid civil time, unavailable tzdata, ambiguous one-off and out-of-range conversion are visible typed errors, not silent host-zone fallback. |
| DST gap and fold | Use named IANA transition dates from pinned tzdata; compare preview and actual resolution. | Positively identified gap is skipped with visible history; fold resolves once per frozen policy; stored rule/zone/tzdata revision makes old occurrence immutable. | No silent shifting, duplicate fold occurrence, or relabeling a resolution failure as a normal gap. |
| Pause, resume, missed work | Pause across due times, resume after several eligible missed times, and test one active occurrence overlap. | Paused nominal occurrences are recorded as skipped; eligible misses coalesce according to the frozen policy with range/count; no unbounded catch-up; next-due is a projection of history. | No storm, concurrent duplicate occurrence, or replay of paused work. If W0’s policy is not frozen, mark this scenario blocked rather than choose a value. |
| Runtime wake and result | With coordinator awake, let a due occurrence wake a real dormant target and run through ordinary F5 claim/begin_run and broker; inspect result/history and actionable decision. | One occurrence links to task/obligation/wake/run only as each exists; actual start/delivery/finish timestamps are truthful; ordinary result stays in routine/task history, actionable question enters inbox. | Routine/timer never calls adapters directly, bypasses human-control hold, or retries Unknown effects. Missing target/authority/credential remains a durable typed failure. |
| Restart and crash windows | Close/reopen and use subprocess fault points around occurrence commit, claim, begin_run and result persistence. | Reopen yields one committed occurrence and truthful unresolved/running/completed state; retries converge by stable key/command. | No duplicate task/run/effect, false completion, or lost old revision. Do not terminate the owner’s real work or alter the system clock. |
| Edit/delete/cancel | Edit definition revision, disable/delete future production, and separately request cancellation of active work. | Past occurrence keeps original immutable work/source/rule revision; future due calculation follows new definition; stop-future and cancel-active are distinct actions. | No silent cancellation of a committed effect and no mutation of historical occurrence records. |

## Required evidence and honest limits

- Pair native recording/screens with real public Runtime/SQLite event, receipt, and effect/outbox identities for the same candidate.
- Keep keyboard-only, accessibility, minimum window, both themes, stale/error/conflict/held states, and text truncation visible in the walkthrough index. Reuse slice-04 authority for focus, contrast, motion and minimum-size criteria.
- Run locked format, strict all-target Clippy, tests and doctests through the repository’s current cargo gate after code exists; also build/launch the actual release app. These are future gates, not completed results.
- W5a/b/c remain serial. A missing W3 API, accepted W0 decision, W4 visual authority or W2/W3 integration is a named blocker. This plan does not claim the W5 proof contract or GOAL 13 is satisfied.
