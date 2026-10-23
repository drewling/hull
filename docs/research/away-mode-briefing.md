# Away mode and return briefing

Checked 2026-10-21 UTC for GOAL.md requirements 9-10. This is autonomy policy research, not authorization to send messages, spend money, or change an authenticated owner environment.

**Superseded policy recommendation, clarified 2026-10-22:** the accepted domain model and slice 07 PLAN use app-wide presence with no mandatory expiry. Historical time-bounded/auto-expiry recommendations and proof targets below apply only if optional user-selected expiry is separately accepted. They do not require expiry or override the accepted policy. Hard limits remain enforced.

## OSS examples and adjacent evidence

| Example | Verified source, date and licence | What it does and does not establish |
|---|---|---|
| [Goose](https://github.com/aaif-goose/goose/tree/7143dddf732be1b259f2fde83f225b44d10caf71), commit 2026-10-21 | [Permission modes guide](https://github.com/aaif-goose/goose/blob/7143dddf732be1b259f2fde83f225b44d10caf71/documentation/docs/guides/managing-tools/goose-permissions.md), Apache-2.0 | Documents auto, manual, smart-approval and chat-only modes; session-scoped mode; allow/deny actions. Guide explicitly notes classification is best effort and interpreted by the LLM. Treat as a useful warning and UI/policy precedent, not a safety guarantee. |
| [OpenHands Agent Canvas](https://github.com/OpenHands/OpenHands/tree/9057a57f4a7b5a74e93989090edaffc21e3554ff), commit 2026-10-20 | [README](https://github.com/OpenHands/OpenHands/blob/9057a57f4a7b5a74e93989090edaffc21e3554ff/README.md), MIT | Current control-center example for local, persistent agent backends and scheduled automations. It is not evidence of Hull-style bounded away-mode authorization or a return briefing. Its runtime is not a Rust implementation to port. |
| [OpenRig owner fork, published as openjig](https://github.com/tayoonabule/openjig/tree/e69be7b8bd72daefda1cc638d7d0c30fba8b07d3), Apache-2.0 | [`idle-gate-qitem.ts`](https://github.com/tayoonabule/openjig/blob/e69be7b8bd72daefda1cc638d7d0c30fba8b07d3/packages/daemon/src/domain/policies/idle-gate-qitem.ts) and [`watchdog-scheduler.ts`](https://github.com/tayoonabule/openjig/blob/e69be7b8bd72daefda1cc638d7d0c30fba8b07d3/packages/daemon/src/domain/watchdog-scheduler.ts) | Independent activity/needs-input signals, bounded audited wake, and explicitly wake-only behavior. Take conservative wake and evidence semantics, not a general license to answer on behalf of the user. |

## Recommendation

**Inference from Goose's modes, its explicit classification caveat, and OpenRig's audited wake boundary:** model autonomy as an explicit, time-bounded policy layered over *every* seat, route, schedule, MCP tool, project and message destination. Presence/away is not itself an authorization bit. A central deterministic policy evaluates structured action intents before effects. The model may propose classifications; it cannot self-grant permission.

Default approval is required for the hard limits in GOAL.md: spending/payment, client-facing messages or publication, destructive or irreversible operations. Preserve these as non-overridable guards even in away mode. In addition, show a concise adjustable allowlist and scope it by project, seat/tool, destination and time. Any unknown classification, missing context, policy conflict or exceeded budget fails closed to the decision inbox. Don't turn a user's general "take care of things" request into blanket access.

Persist the policy snapshot and rationale used for each decision with stable action/effect ID, input evidence references, guard result, delegated seat and timestamps. Make an idempotent decision before executing an effect. If dispatch or acknowledgement fails, reconcile by effect ID instead of sending twice. An approved decision never licenses a different payload, recipient or operation. Ask once for a truly blocking decision; leave unrelated work moving.

The return briefing should be generated from the durable event log, not a new model recollection. Group completed work, user-visible decisions made and why, unresolved decisions, failures/retries, spend and effects by project. Link to the exact evidence and transcripts. Separate "done", "attempted" and "blocked"; identify any uncertain cost or side effect. Preserve read/unread state and acknowledge actions without deleting source events. Keep the brief scannable and make expansion available.

## UI evidence

[Slack set status](https://mobbin.com/screens/174ec472-ef7a-427c-969a-d6ba5bb55e18), searched and high-resolution image inspected 2026-10-21: a status is distinct from the message area, has explicit text and a selectable automatic expiry (30 minutes through custom date/time). This is adjacent presence UI, not away-mode authority. Reuse the explicit expiry pattern, paired in Hull with a visibly separate autonomy policy and non-bypassable limits.

[Linear inbox empty/unread state](https://mobbin.com/screens/18c6955a-c42f-4cc1-9aa2-0276456720fb), searched and high-resolution image inspected 2026-10-21: inbox count, clear selected/empty state and project/task context. It is not a return briefing example. Adapt source grouping and unread count; keep decision inbox separate from an informational chronological briefing. Both are web UI references, not code licences.

## Proof targets and unresolved boundaries

Test that auto-expiry restores the prior policy; sleeping across expiry does not retain expanded access. Enumerate every irreversible action route, including MCP and routine tools. Inject ambiguous user intent, duplicate dispatch, unavailable source transcript and incorrect cost, then prove no unauthorized effect and truthful uncertainty in the brief. Slice 02 needs to decide whether away policy is app-wide or scoped per project, without weakening the hard limits. No inference here proves Goose/OpenHands systems prevent every unsafe model action.

## Store briefing evidence boundary (2026-10-23)

The Store briefing links work evidence only through the exact task and obligation relation, with its source-event cursor no later than the represented completion. Decision evidence is intersected with the latest persisted decision metadata and the evidence pins in the represented event. Returned `ArtifactRef` values establish a durable reference, not that a file still exists or still matches its content hash. The Store currently has no artifact removal/redaction registry, so it cannot distinguish an unavailable reference from one that was never attached, and it does not invent an `Unavailable` marker. Consumers must re-authorize and verify the reference and hash when opening it.

Briefing project-event reads are authorized-project keyset scans with a 10,000-event and 32 MiB projection ceiling. Owner-global policy reconstruction has the same ceilings. Exceeding either returns `LimitExceeded`; the Store does not silently truncate semantic history. The event index added for these scans is additive and does not rebuild the shared event table.
