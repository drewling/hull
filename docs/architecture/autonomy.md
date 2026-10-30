# Autonomy

Product direction, updated 2026-10-26. This replaces the earlier A2 permission design and the later ask-first list. It is a build contract, not a claim that the runtime already implements it.

## One switch

Hull is a highly autonomous team on the user's own machine. One app-wide autonomy switch, presented as "I'm away", lets the team continue work and answer decisions on the user's behalf. There is no second self-answer switch, tool-class permission matrix, evaluation unlock or ask-first list. Turning autonomy off stops new automatic decision answers. It does not turn ordinary tools into approval prompts or pretend already dispatched work has been undone.

Seats work inside their project and on the machine without per-action approval. Reading, editing, running shell commands and using configured MCP tools are normal work. Keep the existing project-root checks for project-scoped file tools. This direction does not remove path containment or silently expand one project's file tool into another project's root.

## No approval gate

No consequence category automatically creates an approval prompt or inbox hold. There is no monetary approval, spending cap on seats or seat-count cap, including agent-created seats. Show actual cost per mission and seat. Unattended seats run unlimited by default; limits are opt-in through the headless CLI only.

The default base, lead and operator prompt layers each carry the same soft guidance: "Avoid irreversible harm outside the project and think twice before anything that cannot be undone." This discourages careless actions, not a block, approval requirement or decision-inbox hold. Questions needed to understand the user's work remain ordinary decisions, not an approval taxonomy.

## Runtime and Store seam

Runtime uses the existing run, tool, decision and continuation paths. Store records an automatic answer and its continuation in the same transaction as the decision event and command receipt. Automatic answers are visibly automatic, not forged user answers. Use the compact user model when useful, retain the basis and source links, and show uncertainty honestly. A holdout score is evidence about answer quality, not permission to edit files or dispatch tools.

Keep command replay, concurrent-answer conflict handling, owner/run fencing, human takeover, cancellation, project-root checks and uncertain-effect recovery. Those protect the user's work and prevent duplicate or stale execution. They are not per-action approval gates. Do not add a new queue, permission service or alternative harness. Remove the old consequence list, six-class taxonomy, hash-pinned approvals, per-class permission gates, policy/model/evaluation revision checks as autonomy permission gates, and disclosure/consent prompts for ordinary work. Keep ordinary record versions where needed to prevent lost updates or answering an already resolved request.

## Transcript and return briefing

Record user messages, automatic decisions and their basis, tool calls, shell/MCP activity, results, failures, held work and actual usage in the existing transcript/event history. Never print credentials or hidden provider reasoning. Output limits must be visible, with durable references where content is stored separately, not a claim that omitted output was recorded in full.

The return briefing comes from that same history: what happened, decisions made and why, what failed or is uncertain, and what still needs the user. Answered is not executed, submitted is not completed, and an uncertain external effect is not safe to retry blindly.

## Durable tool activity for Away and seat history

This is a proposed Slice 07 contract, not an implemented activity feed. Main records `EffectIntent` with run, attempt, effect, call, tool name and argument hash, and `EffectSettled` with typed `ToolOutcome`; the latter can contain raw content. Transcript `ToolResult` also carries call/effect and outcomes. Runtime's `ToolActivitySnapshot` is a transient run-level watch state, not a durable per-call log. These facts do not prove every tool call is durably represented or safely redacted.

For each admitted tool call, project the committed project, seat, run, attempt, call and effect identities, monotonic event cursor, event time, safe tool category/name and truthful lifecycle status: admitted or dispatched, observed start only where actually proven, and terminal success, error, denied, cancelled or unknown. A proposed call is not execution. Preserve authoritative outcome distinctions; unknown is not success or failure. Correlate existing effect and transcript records by exact IDs, without repeating side effects or double counting replay. Add a durable redacted lifecycle record only where existing events cannot represent a call or a pre-dispatch denial; persist it with the corresponding state transition and deduplication receipt where applicable. Live output is optional and never evidence of completion.

Store all call identities and outcome classes needed for an honest audit, not only errors. For the Away briefing, summarize repetitive calls by safe category and outcome counts with interval-scoped links to underlying seat activity, not generated claims about file changes or accomplishments. Preserve failures and uncertain outcomes as separately discoverable facts. A count is not a work-completion claim. Seat view can page individual calls; briefing need not enumerate every successful call. Scope each item to the interval using its event cursor, not wall-clock guesses, and distinguish an action begun before the interval from a settlement during it.

The activity projection is allowlist-only: no raw arguments, result bodies, paths, command lines, URLs, headers, environment variables, credentials, arbitrary tool-provided error text or argument hashes in the new user-facing summary. Even tool names may contain user-controlled identifiers: map known names to safe categories and use a generic label for unknown names. Display a safe bounded outcome class rather than claiming arbitrary text is redacted. Existing `EffectSettled` and transcript artifacts may already contain raw tool data; this contract does not claim to scrub them or alter their separate access and retention rules. Never copy them into the new projection or logs. Detail access, if added later, requires its own authorization and privacy contract.

Provide project-authorized bounded cursor pages for seat history and interval-authorized Away briefing. Bind opaque cursor claims to project, seat or interval, filters and a fixed high-water mark, validate on every page, use stable event-cursor ordering and reject mismatches rather than silently skip. Reconnect from the last applied cursor and deduplicate by event/effect identity; preserve the original interval boundary and frozen high-water across pages. New events appear on an explicit refresh, not halfway through an old snapshot. Late settlement remains unknown until its durable event is observed, without changing historical facts. App discards late pages on selection or interval changes, and presents loading, empty and recoverable error separately.

Retain activity facts for the same lifetime as their underlying authorized project journal and transcript, subject to existing project deletion and retention policy. Do not silently add a shorter TTL or promise indefinite retention. When a cursor is no longer available due to retention, return an explicit history-unavailable result and refresh from an authorized snapshot; never imply a complete interval. Bound each page and derived summary in memory, without deleting source evidence to meet UI limits.

Tests: multiple concurrent calls and event order; pre-dispatch denial, cancellation, error, success, unknown and late settlement; restart and replay without duplicates or redispatch; interval boundary and high-water pagination, cursor tampering and project/seat isolation; repeated calls summarized with correct counts and accessible details; no false completion from proposals or live watch; adversarial secret-bearing names, arguments and results never leak into projection or logs; missing history, truncated pages, selection changes and error/empty distinction. Exercise a real App/Runtime/Store path separately from fixture and real-model claims.

## Implementation and acceptance status

Presence storage, interval history and an event-derived briefing projection exist. Those features do not establish the finished no-approval app flow. Slice 07 remains in the same numeric position after slice 06. Its proof contract remains honest until the real implementation and recorded away-period flow demonstrate it. This design change adds no tests, gates or interruption to work already in flight.
