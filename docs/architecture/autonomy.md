# Autonomy

Product direction, updated 2026-10-26. This replaces the earlier A2 permission design. It is a build contract, not a claim that the runtime already implements it.

## One switch

Hull is a highly autonomous team on the user's own machine. One app-wide autonomy switch, presented as "I'm away", lets the team continue ordinary work and answer routine decisions on the user's behalf. There is no second self-answer switch, tool-class permission matrix, or evaluation unlock. Turning autonomy off stops new automatic decision answers. It does not turn ordinary tools into approval prompts or pretend already dispatched work has been undone.

Seats can do ordinary work inside their project and on the machine without asking for each action. Reading, editing, running shell commands and using configured MCP tools are normal work. Keep the existing project-root checks for project-scoped file tools. This direction does not remove path containment or silently expand one project's file tool into another project's root.

## Only the short never-without-asking list

Ask the user before:

- Sending anything client-facing.
- Causing irreversible harm outside the project.

These are the owner's limits, not six classes of tools. Ordinary project edits, builds, tests, shell execution and MCP calls do not require per-action approval. A tool name or transport is not a reason to block it. Shell and MCP are ordinary tools, not an "unclassified" category that defaults to denial. Spending money is not an ask-first category. Show actual cost per mission and seat without imposing seat spending caps. Unattended seats run unlimited by default; limits are opt-in through the headless CLI only.

An action that actually crosses either of these two limits waits in the existing decisions inbox for the user's answer. Explain the intended consequence plainly and record the answer. Do not require an action hash, a separate approval grant, policy-revision pins, or repeated per-class checks. If the proposed consequence materially changes after the answer, ask about the changed consequence rather than treating old consent as permission for something else. Do not disguise a forbidden action as an ordinary shell command or MCP call.

## Runtime and Store seam

Runtime uses the existing run, tool, decision and continuation paths. Store records an automatic answer and its continuation in the same transaction as the decision event and command receipt. Automatic answers are visibly automatic, not forged user answers. Use the compact user model when useful, retain the basis and source links, and show uncertainty honestly. A holdout score is evidence about answer quality, not permission to edit files or dispatch tools.

Keep command replay, concurrent-answer conflict handling, owner/run fencing, human takeover, cancellation, project-root checks and uncertain-effect recovery. Those protect the user's work and prevent duplicate or stale execution. They are not per-action approval gates. Do not add a new queue, permission service, or alternative harness. Remove the old six-class taxonomy, hash-pinned approvals, policy/model/evaluation revision rechecks as autonomy permission gates, and disclosure/consent prompts for ordinary in-project work. Keep ordinary record versions where needed to prevent lost updates or answering an already resolved request.

## Transcript and return briefing

Record user messages, automatic decisions and their basis, tool calls, shell/MCP activity, results, failures, held actions and actual usage in the existing transcript/event history. Never print credentials or hidden provider reasoning. Output limits must be visible, with durable references where content is stored separately, not a claim that omitted output was recorded in full.

The return briefing comes from that same history: what happened, decisions made and why, what failed or is uncertain, and what still needs the user. Answered is not executed, submitted is not completed, and an uncertain external effect is not safe to retry automatically.

## Implementation and acceptance status

Presence storage, interval history and an event-derived briefing projection exist. The one-switch automatic-answer path, the two-limit behavior and the finished app flow are not established by those storage features. Slice 07 remains in the same numeric position after slice 06. Its unchecked proof contract remains unchecked until the real implementation and recorded away-period flow demonstrate it. This design change adds no tests, gates or interruption to work already in flight.
