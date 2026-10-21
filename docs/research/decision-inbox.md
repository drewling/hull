# Decision inbox

Research checked 2026-10-21 UTC. Slice 01 recommendation, not implemented behavior. Covers GOAL.md requirement 9 and the inbox boundary for requirements 7, 8 and 10. Proposed answers arrive in slice 06, autonomous answering and return briefing in slice 07. Slice 05 must already support manual answers without either.

## Decision

One cross-project inbox is an actionable list of questions, not a second transcript feed. The owner talks to the advisor lead, while every item preserves the original asking seat and routing chain. Selected detail shows **who asks, what is blocked, the decision, and the suggested answer when one exists**. Use an explicit answer/revision protocol, not free-form text pasted into whichever terminal is active. Grounding: typed human decisions in LangChain [I1], confirmation deduplication in OpenHands [I2], and OpenRig's durable resolve/escalation boundary [I3].

Mode: Operate. An owner should be able to answer a straightforward request from its summary and detail without reconstructing agent chat. No bulk approval, confidence threshold invented by design, or hidden expansion of authority.

## Current OSS examples

| Source | Checked version and licence | Take | Leave |
| --- | --- | --- | --- |
| I1 LangChain human-in-the-loop middleware | `e6d83ef6a6e2482cd55691023c51e45d7584a94f`, commit 2026-10-20. MIT. [Typed review actions](https://github.com/langchain-ai/langchain/blob/e6d83ef6a6e2482cd55691023c51e45d7584a94f/libs/langchain_v1/langchain/agents/middleware/human_in_the_loop.py) | Per-request permitted decisions: approve, edit, reject, respond. Show action name/arguments and bind the response to the actual request. | Python framework dependency, generic approval UI for every question. A question's answer and authorization to run a tool are different types. |
| I2 OpenHands | `9057a57f4a7b5a74e93989090edaffc21e3554ff`, commit 2026-10-20. MIT. [Confirmation controls](https://github.com/OpenHands/OpenHands/blob/9057a57f4a7b5a74e93989090edaffc21e3554ff/src/components/shared/buttons/conversation-confirmation-buttons.tsx), [mutation](https://github.com/OpenHands/OpenHands/blob/9057a57f4a7b5a74e93989090edaffc21e3554ff/src/hooks/mutation/use-respond-to-confirmation.ts) | Explicit waiting state, visible risk, suppress repeated shortcut submissions, use a confirmation API. | Conversation-local-only approval and client-only deduplication as a correctness guarantee. Hull needs engine-side idempotency across windows/restarts. |
| I3 OpenRig | Owner-fork baseline `e69be7b8bd72daefda1cc638d7d0c30fba8b07d3`, published as `openjig`, inspected 2026-10-21. Apache-2.0. [Queue repository](https://github.com/tayoonabule/openjig/blob/e69be7b8bd72daefda1cc638d7d0c30fba8b07d3/packages/daemon/src/domain/queue-repository.ts), [queue routes](https://github.com/tayoonabule/openjig/blob/e69be7b8bd72daefda1cc638d7d0c30fba8b07d3/packages/daemon/src/routes/queue.ts) | Durable work identity, human intent, transition history and answer routing. Installed `rig queue resolve --help` describes recording a decision and unparking work without closing it. | Assuming an answer closes the work or proves delivery to the requesting seat. Terminal input as the native answer channel. |

All are primary source inspections, accessed 2026-10-21, not runtime tests. No source code is ported here. Later adaptations require provenance. Deprecated `langgraph.prebuilt.interrupt` types were also inspected and explicitly point to moved LangChain APIs, so use I1 rather than making the deprecated API the design contract.

## Mobbin evidence, inspected images

- [Lemni inbox](https://mobbin.com/screens/a51199fe-5119-4d13-aac6-c93247c6071e): left navigation, selected inbox row, central thread, right details with status/priority/assignee. An approved action is visibly attributed inside the thread. Take list/detail continuity and actor attribution. Leave email-centric metadata and the permanent third details rail at smaller widths.
- [Asana approval detail](https://mobbin.com/screens/e94342b0-adf8-4b9e-85ce-c01c0909cf9a), from [Requesting a change flow](https://mobbin.com/flows/c4ec6057-9f0c-4df8-a47f-80c91b32dc36): task list remains visible beside detail. **Approve**, **Changes requested**, and **Reject** sit together above task context. Take explicit alternatives and persistent context, not a single ambiguous Done button.
- A search for Linear inbox returned [notification settings](https://mobbin.com/screens/fbb07294-5214-4769-97e0-f2bd9f8cb36a). The downloaded image was inspected and rejected as evidence for inbox triage. Search metadata alone was not treated as visual proof.

Images inspected 2026-10-21 through native Mobbin MCP and high-resolution downloads. No Mobbin images are redistributed, only canonical citations. None of these screens establishes reliable routing, authorization or proposed-answer quality.

## Proposed structure and copy

```text
Decision inbox              Waiting 3 | Answered | Answered for you
All projects                Filter by project / blocked work

API fallback policy         [detail]
Hull · Builder via Lead     Asking: Builder, via Hull Lead and Advisor
Blocks: provider retry      Blocks: fallback implementation
Waiting 8m                  Question: which provider should take over?
                            Context / options / source links
                            Suggested answer: ... [only when available]
                            Why this answer / user-model evidence [slice 06]
                            [Use suggested answer] [Edit answer] [Reply]
```

List rows carry concise question, project, original asker, blocking impact, age, and status. Sort waiting items by explicit urgency/blocking impact, then oldest first. Preserve the selected row when new items arrive rather than jumping the owner to a new question. Cross-project context must be visible even when a project filter is active. A project-local badge opens this same inbox filtered to that project, not a separate queue.

Detail must show: original question, optional mission/slice, requesting seat and occupant, route through leads, options/tradeoffs, source links, proposed answer if present, proposed-answer basis, and the scope of what the answer authorizes. Long transcripts are expandable evidence, not the question itself. An absent proposed answer is **No suggestion yet**, never fake confidence or disabled manual answering.

- Ordinary question: **Reply** with free text or explicit options. If a suggestion exists, **Use suggested answer** is one action. **Edit answer** preserves the original suggestion and records the correction.
- Tool/action approval: exact action and consequential arguments, then permitted **Approve**, **Edit**, or **Reject** choices. Never relabel approve as an innocuous reply. Existing hard limits apply regardless of suggestion confidence.
- Read-only update: appears in briefing/activity, not Waiting. A result becomes a decision only when it has a concrete question or required authorization.
- Answered for you: later autonomous-answer records show actor, policy basis, answer, reason and affected work. **Correct this decision** is a new revision routed to the seat, not a retroactive rewrite of history or a promise to undo executed side effects.

These are proposed Hull semantics derived from I1/I2 plus the inspected Asana alternatives. They are not claims that those products implement Hull's advisor hierarchy.

## Response and delivery contract

Keep request, decision and delivery state separate. Recommended engine payload: decision ID, request revision, project, optional mission/slice, original seat and occupant generation, route, question/action kind, allowed responses, blocked work IDs, suggested-answer revision and basis when available, actor, answer, timestamp, and idempotency key.

| State | Owner-facing behavior |
| --- | --- |
| Waiting | Answer enabled for current revision. Viewing is not approval. |
| Saving answer | Disable duplicate action/shortcut, keep answer draft visible. |
| Answer recorded, delivery pending | Durable answer exists, worker has not acknowledged it. Display this truth, not **Unblocked**. |
| Delivered / acknowledged | Show target and time. Work may still be running or fail for another reason. |
| Target dormant | Persist answer, wake through normal scheduler/lifecycle path, retain pending delivery until accepted. |
| Target under human control | Retain delivery under [typing guard](seat-view-takeover.md). Show **Answer recorded · delivery held**. Returning control does not silently replay it. |
| Superseded / stale revision | Disable old response. Show updated question and preserve the draft for explicit review. Never send the old answer to a replacement occupant. |
| Save failure / offline | Keep draft, explain retry. Do not claim receipt. Retry same key without recording a second decision. |
| Already answered elsewhere | Show authoritative answer and actor. User may submit a correction as a new revision, not race a second first answer. |

The engine must validate authority and request revision, atomically record the answer plus routing event, and deduplicate retries. Client-side disabling from I2 is a usability pattern, not sufficient durability. Keep domain events transport-neutral so later mobile notifications can carry a decision ID without building mobile access now.

## Keyboard, access and volume

Use arrows for row selection when the list has focus, Tab for list/detail/action traversal, and Cmd+Enter to submit only within focused decision detail or its reply editor. Plain Enter opens, never globally approves. Palette dismissal restores prior focus. Do not bind a bare letter to approval while an editor/terminal has focus. Announce answer save/delivery changes without rereading a streaming transcript. Labels, icons and text convey waiting/risk, not color alone.

Support empty **Nothing waiting**, filtered-empty **No waiting decisions in this project**, initial loading, disconnected/stale data, long questions, no suggestion, and many projects. Virtualize large lists and preserve ID-based selection. Do not re-sort under the pointer during an answer gesture.

## Acceptance scenarios for slices 05 to 07

1. An ad-hoc question without mission/slice routes advisor-to-origin correctly and retains the chain in detail/history.
2. A manual answer works before the user-model feature exists. A suggestion can be accepted once or edited with correction provenance when slice 06 arrives.
3. Double click, held Cmd+Enter, retry after network failure, and a second window cannot create contradictory first answers.
4. Worker sleep, crash, human-control protection, and delivery failure never lose a recorded decision or falsely show **Unblocked**.
5. Changed action arguments/request revision invalidate old approval. No stale answer reaches a replacement occupant without explicit rerouting.
6. Automatic answers remain inspectable and correctable, while hard-limit actions never gain authorization from confidence alone.
7. Inbox remains keyboard-usable with long questions and 100+ waiting rows. This is a test fixture size, not a product limit.

Unverified: no live Hull routing, model suggestions, autonomous answers or accessibility/runtime tests. The report defines contracts for the relevant future slices and does not claim those outcomes are proven.
