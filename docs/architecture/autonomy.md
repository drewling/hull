# Autonomy

Product direction, updated 2026-10-30. This replaces the earlier A2 permission design and the later ask-first list. It is a build contract, not a claim that the runtime already implements it.

## One switch

Hull is a highly autonomous team on the user's own machine. One app-wide autonomy switch, presented as "I'm away", lets the team continue work and answer decisions on the user's behalf. There is no second self-answer switch, tool-class permission matrix, evaluation unlock or ask-first list. Turning autonomy off stops new automatic decision answers. It does not turn ordinary tools into approval prompts or pretend already dispatched work has been undone.

Seats work inside their project and on the machine without per-action approval. Reading, editing, running shell commands and using configured MCP tools are normal work. Keep the existing project-root checks for project-scoped file tools. This direction does not remove path containment or silently expand one project's file tool into another project's root.

## No approval gate

What the user asks Hull to do is the authorization. Spending money and client-facing sends are not default approval gates. No consequence category automatically creates an approval prompt or inbox hold. There is no monetary approval, spending cap on seats or seat-count cap, including agent-created seats. Show actual cost per mission and seat. Unattended seats run unlimited by default; limits are opt-in through the headless CLI only.

The default seat prompt carries soft guidance: "Avoid irreversible harm outside the project and think twice before anything that cannot be undone." This discourages careless actions, not a block, approval requirement or decision-inbox hold. Questions needed to understand the user's work remain ordinary decisions, not an approval taxonomy. Runtime calls configured providers; provider and source configuration remain the boundary for the current behavior.

## Runtime and Store seam

Runtime uses the existing run, tool, decision and continuation paths. Store records an automatic answer and its continuation in the same transaction as the decision event and command receipt. Automatic answers are visibly automatic, not forged user answers. Use the compact user model when useful, retain the basis and source links, and show uncertainty honestly. A holdout score is evidence about answer quality, not permission to edit files or dispatch tools.

Keep command replay, concurrent-answer conflict handling, owner/run fencing, human takeover, cancellation, project-root checks and uncertain-effect recovery. Those protect the user's work and prevent duplicate or stale execution. They are not per-action approval gates. Do not add a new queue, permission service or alternative harness. Remove the old consequence list, six-class taxonomy, hash-pinned approvals, per-class permission gates, policy/model/evaluation revision checks as autonomy permission gates, and disclosure/consent prompts for ordinary work. Keep ordinary record versions where needed to prevent lost updates or answering an already resolved request.

## Transcript and return briefing

Record user messages, automatic decisions and their basis, tool calls, shell/MCP activity, results, failures, held work and actual usage in the existing transcript/event history. Never print credentials or hidden provider reasoning. Output limits must be visible, with durable references where content is stored separately, not a claim that omitted output was recorded in full.

The return briefing comes from that same history: what happened, decisions made and why, what failed or is uncertain, and what still needs the user. Answered is not executed, submitted is not completed, and an uncertain external effect is not safe to retry blindly.

## Implementation and acceptance status

Presence storage, interval history and an event-derived briefing projection exist. Those features do not establish the finished no-approval app flow. Slice 07 remains in the same numeric position after slice 06. Its proof contract remains honest until the real implementation and recorded away-period flow demonstrate it. This design change adds no tests, gates or interruption to work already in flight.
