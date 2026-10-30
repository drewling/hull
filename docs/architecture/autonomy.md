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

### Latest returned interval

Runtime owns a read-only `latest_returned_away_interval` API backed by Store's durable presence journal. It returns the most recently completed Away-to-Present interval in committed event order, including its stable ID and original bounds, or `None` if none has returned. A newer active interval does not erase the latest returned one. Replay validates the journal in one read transaction; malformed history or storage failure is an error, not an empty result. The API does not create an interval or mark a briefing read. Existing interval-specific bounded briefing pagination remains the source of activity, with its snapshot cursor and truthful errors.

After a successful Away-to-Present transition the App reloads presence, reads the latest returned interval and fetches its briefing by ID. Open the briefing only when that return has activity; distinguish loading, empty and failed reads, preserve access to the returned interval on later visits and restart, and fence asynchronous results against a newer transition or selection. Do not reopen an older briefing in response to a newer return. CLI uses the same Runtime read and interval-specific briefing rather than `active_interval`, which is absent while Present. Current main lacks this read; UI1 branch `42fe0dcf` already adds Store replay, Runtime forwarding, and an App caller, so integrate and review that existing seam rather than duplicate it. First code step: validate the existing Store/Runtime read and UI handoff against concurrent transitions, no-history, malformed journal, restart, active-new-interval and paginated briefing cases, then wire the CLI consumer in its own cohesive code change. Ownership: Store for journal replay, Runtime for the read boundary, App and CLI for their respective consumers. Native return-to-briefing proof remains separate.

**App request and return fencing:** Assign a monotonically increasing request generation to every policy refresh, latest-returned lookup and briefing snapshot. A newer return, policy transition, project/context change, explicit refresh or disposal supersedes older relevant requests; results may update loading, error, interval, page, seen state or navigation only if their captured generation and context still match. Start the new lookup or first-page request even when an older request is in flight: replace/supersede it rather than dropping the new request behind a shared loading flag. Pagination is tied to the current interval, context and snapshot high-water; append only its expected cursor once, never merge an old interval or snapshot into a newer one. A duplicate same-snapshot page request may be coalesced, but must not suppress a newer return.

`open_after_return` is a one-shot intent bound to the successful return and its generation. Set it only after that transition succeeds. Clear it for the matching generation on policy-read, interval-read or first-page error, `None`, an empty first page, non-Present policy, or supersession. Older callbacks must not clear or trigger a newer intent. Failed reads retain an explicit retry path, but a later retry does not silently resurrect automatic navigation from a failed return. Auto-open at most once only for the matching still-Present returned interval and a nonempty first page (including a nonempty continuation), using the existing seen-snapshot rule. A deliberate later open can read the latest returned interval without auto-opening.

Build order: UI1's small Store and Runtime PR publishes the read first. The App owner then integrates that exact merged seam and the fencing in its own code PR. The existing CLI owner can consume the same API once available. Keep the contract with the App code PR, not a standalone docs PR. Regression checks must exercise delayed old policy, interval and page completions after a newer return, Away or context change; superseding an in-flight first page; error then retry without surprise navigation; empty and paginated activity; and exactly-once auto-open. Native return proof is separate.

### Returned briefing: user-facing acceptance

This is the target for the existing App flow, not evidence that it has shipped. The recorded away-period proof remains in Slice 07.

- After the user changes Away to Present successfully, open “While you were away” once only if the matching returned interval has recorded activity or waiting items. Show a concise, event-linked briefing card for each recorded item: what happened, what is waiting, and a decision and its basis only where recorded. Include failures or uncertain outcomes without calling them success. Links open the relevant recorded work or decision only when available; do not invent one.
- If a count is shown, count only the items actually loaded and label it “{count} shown” while more pages exist. Never present a partial page as the total or a failed read as zero. Offer “Load more” for an available continuation. Do not count raw activity as finished work.
- The user can dismiss the briefing and return to the prior destination without losing the selected project or draft. A deliberate action at the Away control reopens the latest returned briefing, including after restart. Dismissal does not delete history or cancel work.
- No automatic opening on app launch, on a failed return, on an empty returned interval, or after a failed read and later retry. On an explicit open of a successfully loaded empty interval, say “Nothing to show from your time away.” If no returned interval exists, say “No time away recorded yet.” Keep these distinct from errors.
- On a failed read, say “Could not load what happened while you were away.” Offer **Retry** and keep any already loaded items visible with “Some items could not be loaded.” Do not mark a failed or undisplayed snapshot seen. A successful retry updates the explicitly open view but does not unexpectedly navigate to it.
- QA checks a return with activity and waiting, empty return, failed read and retry, dismissal and reopen, restart, and a multi-page result. Compare the visible entries with the same interval's recorded history, preserving uncertainty and distinguishing assignment closure from whole-work completion. Verify stale and superseded requests do not reopen an old briefing. This is the existing proof, not a new acceptance gate.

## Implementation and acceptance status

Presence storage, interval history and an event-derived briefing projection exist. Those features do not establish the finished no-approval app flow. Slice 07 remains in the same numeric position after slice 06. Its proof contract remains honest until the real implementation and recorded away-period flow demonstrate it. This design change adds no tests, gates or interruption to work already in flight.
