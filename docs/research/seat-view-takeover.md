# Seat visibility and takeover

Research checked 2026-10-21 UTC. Slice 01 recommendation, not a shipped capability. Implements GOAL.md requirements 5 and 11. Read alongside [shell](ui-shell-command-palette.md) and [inbox](decision-inbox.md).

## Decision

Observe without interrupting. Make **Pause delivery**, **Take control**, and **Stop current work** distinct operations. Taking control must first establish effective input protection, then stop new agent work at a harness boundary, then expose human input. Never label a requested pause as effective protection. Returning control permits new delivery but does not replay retained messages. This recommendation combines OpenRig's delivery safety [S1], jcode's separate cancel/soft-interrupt verbs [S2], and Zeron's live agent visibility [S3].

Mode: Operate. Audience: the owner scanning a busy team or intervening in one seat. Success: understand what a seat is doing, intervene without mixed human/automatic input, then return it without lost work or surprise replay. No decorative topology graph as the primary work surface.

## Current source examples

These are the strongest candidates inspected for this job, not a claim to exhaustively rank all OSS. Links identify inspected versions. Observation date is not a release date.

| Source | Checked version and licence | What to take | What to leave |
| --- | --- | --- | --- |
| S1 OpenRig | Owner-fork baseline `e69be7b8bd72daefda1cc638d7d0c30fba8b07d3`, published as `openjig`, inspected 2026-10-21. Apache-2.0. [Guard source](https://github.com/tayoonabule/openjig/blob/e69be7b8bd72daefda1cc638d7d0c30fba8b07d3/packages/daemon/src/domain/seat-delivery-guard.ts), [release explanation](https://github.com/tayoonabule/openjig/blob/e69be7b8bd72daefda1cc638d7d0c30fba8b07d3/docs/releases/v0.6.0.md) (section "Protect a seat where you type by hand") | Desired/effective protection, serialized delivery boundary, occupant binding, retained versus delivered distinction. | Terminal typing as Hull's coordination transport. Reimplement semantic guard in Hull's typed engine commands. |
| S2 jcode | Owner-fork baseline `9aad73a2ce973c0c9e3be575b6e77cad317b5055`, inspected 2026-10-21. MIT. [Backend interruption methods](https://github.com/tayoonabule/jcode/blob/9aad73a2ce973c0c9e3be575b6e77cad317b5055/crates/jcode-tui/src/tui/backend.rs) | Separate cancel generation, background tool, and soft interrupt at a safe point. | Treating a soft message as proof that execution stopped. Reusing the terminal UI as Hull's UI. |
| S3 Zeron | `911ec56e412786f706f58b7d0bda5729c9d5d488`, commit 2026-10-19. MIT. [Session lanes](https://github.com/zeronsh/zeron/blob/911ec56e412786f706f58b7d0bda5729c9d5d488/crates/ui/src/shell/session_lanes.rs), [architecture](https://github.com/zeronsh/zeron/blob/911ec56e412786f706f58b7d0bda5729c9d5d488/ARCHITECTURE.md) | Live status rows and progressive disclosure of finished agents. UI is a viewport over an engine, not the runtime owner. | Its chat/subagent hierarchy as the seat model. Hull seats are durable positions and survive occupant replacement. |

Study Zed's focus/action model through the shell report, not copied app code. S1 and S2 may inform later Rust ports only with provenance recorded. This report ports no code.

## Mobbin evidence, images inspected

- [Browserbase running agent](https://mobbin.com/screens/38e3e1bc-2a5c-4f7b-aa64-00ab6f736224): running label, run identifier, elapsed time, chronological tool events, details area, and a top-right **Stop** action. Take explicit runtime state and event-to-detail inspection. The screenshot does **not** demonstrate takeover, safe cancellation, or message retention. Those semantics come from S1/S2, not visual inference.
- [Replit command palette](https://mobbin.com/screens/9bfad190-392c-4ad0-ba1b-6475cd1bd0d8): persistent project context and a named **Stop** action in the searchable overlay. Take discoverable actions with contextual labels, but expose takeover in the seat header too.

Mobbin native MCP initially lacked authentication, then connected after lead's restoration. Returned images and downloaded high-resolution images were inspected on 2026-10-21. No image assets are redistributed in this report. Neither reference validates the safety contract below.

## Primary screen structure

```text
Project / All seats          Search seats      Filter: Needs attention
Pod / Seat         State       Current work       Model   Cost   Updated
Core / Builder     Working     Verify migration   ...     ...    just now
Core / Reviewer    Waiting     Needs decision     ...     ...    2m ago

Selected seat: Builder    Working    Automatic delivery on
[Transcript] [Terminal]    [Pause delivery] [Take control] [More]
Current tool / last event / timestamp
Read-only live transcript, with Jump to latest when scrolled away
```

Show all project seats, including dormant and failed seats, grouped by pod with a flat-list option. Always display seat name, state text, current task summary, provider/model, cost if available, and last observed time. Unknown cost is **Unavailable**, not $0. Mission/slice is an optional detail, never a required parent. Use one selected-seat detail surface, not a wall of independently scrolling terminals. This combines S3's progressive disclosure with the inspected Browserbase event/details hierarchy.

## Recommended state contract

Control ownership, delivery protection, and execution state are separate axes. A single `paused` Boolean is insufficient.

| User action/state | What actually changes | Required visible feedback |
| --- | --- | --- |
| Observe / select seat | Nothing in runtime or delivery. Transcript and terminal are read-only. | Current execution state plus delivery status. |
| Pause delivery | Persist desired guard, serialize with in-flight input, await effective guard. Does not cancel model/tool activity. | **Pausing delivery...**, then **Automatic input paused. Current work may continue.** |
| Take control | Guard first. Request harness quiescence: no new model turns or tool dispatch. Wait for active work to finish or acknowledge cancellation. Only then grant a human input lease bound to seat and occupant generation. | **Preparing control...** with specific running operation. Once effective: **You have control · N held messages**. |
| Stop current work | Explicit cancellation request, independent of delivery protection. Never claim external side effects were rolled back. | **Stopping...**, then terminal execution outcome. If tool cannot stop, show that fact and withhold conflicting control. |
| Human control | Automatic messages, wakes, continuation, compaction and occupant replacement cannot write into this seat. Human input uses a trusted broker path, not a client-supplied bypass flag. | Persistent ownership banner and **Return control** action, including in terminal view. |
| Return control | Save a short hand-back note when provided. Revoke human lease, retain execution paused while guard transitions off, then allow new automatic work when acknowledged. | **Returning control...**, then **Automatic delivery on · N held for review**. Never imply held messages were sent. |
| Review held messages | Inspect individually with sender, age, target generation and reason. Deliver selected valid items as explicit new commands or retire stale ones with an audit reason. | Distinguish **Held**, **Delivered**, and **Retired**. No automatic replay on return, startup, timer, or focus loss. |

**Scope boundary:** input protection is directly supported by S1. Quiescing agent/model/tool execution before granting full human control is Hull's proposed stronger harness contract, not a claim that OpenRig's typing guard does it. If foundation cannot acknowledge that boundary, offer only Pause delivery plus read-only observation. Do not ship a misleading Take control button.

## Edge cases engineering must not guess through

- Guard activation is pending behind a write: keep human input disabled. On failure, remain read-only and offer retry. S1 separates desired/effective state for this reason.
- Active external tool cannot be stopped: show its identity and continuing side-effect risk. The owner may observe or explicitly stop through the supported tool path, but Hull must not present exclusive control prematurely.
- Two windows request control: one engine-issued lease wins, the other observes. Every command carries expected seat, occupant generation and control revision. Stale clients cannot release or type into replacement occupants. Extend S1's binding check, do not key custody by display name.
- Window closes, app restarts, laptop sleeps: persist desired protection and control intent. Re-establish authoritative state before enabling input or automation. Do not treat loss of focus or a timer as consent to return control.
- Held-message storage approaches a limit: show capacity and a durable overflow/error state to sender and owner. Never silently drop or mark held items delivered. Retention policy belongs in foundation, not a UI-only buffer.
- Terminal Escape and Ctrl+C belong to the terminal while it owns input. No global takeover shortcut may consume terminal editing keys. Control actions remain reachable from the palette and header.
- Transcript scrollback stays anchored while new events arrive. A timestamp and disconnected banner prevent stale output from looking live. Selection does not wake dormant seats.

## Acceptance scenarios for slice 04

1. Selecting any live seat produces zero runtime/input mutations. Selecting a dormant seat does not wake it.
2. A write racing Pause delivery can finish before activation, but no human field becomes writable until effective protection is acknowledged. Subsequent automatic input is held.
3. Full Take control waits for guard and execution boundary. Unsupported cancellation remains visible without falsely claiming custody.
4. Human typing, held messages, automatic wake, and occupant replacement racing together cannot write into a protected or replacement target.
5. Return control allows new sends, leaves retained messages held, and records control transitions with actor/time/reason.
6. Restart while controlled restores protection before writers start. A second window and stale revision cannot silently revoke control.
7. Keyboard-only navigation reaches list, transcript, terminal and control actions with a visible focus indicator. State is understandable without color.

Unverified: no Hull engine/UI exists in this slice, no cancellation guarantees tested, no runtime race tests run, and no native UI screenshot comparison performed. These are acceptance requirements for later slices, not completed proof.
