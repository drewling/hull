# Harness: one Rust execution core

Research date: 2026-10-21 UTC. Scope: GOAL.md requirements 1, 3, 5 and 11, with foundation implementation in slice 03. This is decision input for slice 02, not a dependency selection or a claim that a harness was implemented.

## Finding

Adapt jcode's proven turn, interrupt and persistence primitives into a headless Hull execution core. Do not embed its application or reproduce its crate topology. Use Goose and Codex as independent comparisons for session ownership, tool authorization and cancellation, and Rig as the smaller library/runtime alternative. This direction follows the inspected seams in [J1], [G1], [C1] and [R1], not a performance benchmark.

## Current open-source shortlist

These are the three strongest fits among the external candidates inspected, not an exhaustive ecosystem ranking. Revisions were resolved through GitHub on the research date. Dates below are commit dates, not stable-release claims.

| Example | Inspected revision and date | Useful evidence | Fit and licence |
| --- | --- | --- | --- |
| Goose | `7143dddf732be1b259f2fde83f225b44d10caf71`, 2026-10-21 | [Agent config and implementation][G1] separate session manager, provider manager, permission manager and extension manager, and use `CancellationToken`. | Closest independent Rust desktop-agent comparison. Apache-2.0. Study the core, not its whole application stack. The old `block/goose` URL now redirects to `aaif-goose/goose`. |
| OpenAI Codex | `c7234c1174b27d9c55199fba0d546dc27d1b0415`, 2026-10-21 | [Approval boundary][C1] carries call identity, execution environment, permissions and cancellation. [Rollout adapter][C2] delegates recording to `codex_rollout`. | Strong reference for explicit effect boundaries and durable sessions. Apache-2.0, including NOTICE obligations. Do not import its provider-specific product behavior. |
| Rig | `65aec1ffd8d3545596cdbce15962a2724dbeac74`, 2026-10-21 | [Streaming contract][R1] distinguishes provisional provider fragments from committed tool calls/results. [Project overview][R2] separates core, agent, memory and effect-recording crates. | MIT. Potential narrow dependency or reference, not a second harness beside Hull's. Its current coding-agent plugin/ECS layer is not needed for v1. |

Context7 resolved `/0xplaygrounds/rig` and returned current streaming/hook docs on 2026-10-21. Check against the pinned files above before implementing. General web discovery was attempted, but SearXNG engines returned rate-limit/CAPTCHA/access-denied failures. Candidate selection therefore rests on direct primary-repository inspection, not successful search-engine coverage.

## Source map: take and leave

Remote jcode owner-fork checkout: `tayoonabule/jcode` at revision `9aad73a2ce973c0c9e3be575b6e77cad317b5055`, inspected 2026-10-21. Its root `LICENSE` is MIT, copyright Jeremy Huang. Paths below are relative to that public repository and pinned in [J1]/[J2]. The separate local working checkout was at `bbdca493d97f6473b71a248764d13bc9c9b803fb` and contains uncommitted changes; it is not the citation baseline.

| Exact seam | Take into Hull's shape | Leave behind |
| --- | --- | --- |
| `crates/jcode-app-core/src/agent/turn_loops.rs` | Cancellation checked before starting a fresh provider request, bounded recovery distinctions, and clear turn lifecycle. | Terminal printing, subscription notices, batch nudges and other jcode product policy. |
| `crates/jcode-agent-runtime/src/lib.rs` | `InterruptSignal`, monotonic cancellation epoch, wake-before-check discipline, soft interrupts and graceful shutdown concepts. Its tests belong with any adapted cancellation primitive. | Provider-specific retry wording and accidental coupling between lifecycle and presentation. |
| `crates/jcode-app-core/src/agent/tools.rs` | Tool-call/result pairing, bounded persisted output and structured image/result conversion. | Side-pane rendering and fixed limits copied without Hull-specific evaluation. |
| `crates/jcode-base/src/session/journal.rs` | Explicit persisted metadata and append-versus-full journal changes. | Treating the entire transcript as the only operational checkpoint. |
| `crates/jcode-storage/src/session_lease.rs` | Single-owner session persistence as a reference for stale-owner protection. Read the complete implementation during porting. | Assuming an OS process identifier alone proves a live, current owner. |

Remote OpenRig owner-fork repository `tayoonabule/openjig`, revision `e69be7b8bd72daefda1cc638d7d0c30fba8b07d3`, Apache-2.0. The local working checkout is named `openrig` and contains uncommitted changes; the cited queue transition source is the public pinned tree [O1]. It makes typed transitions authoritative rather than parsing authored prose. Reuse that distinction at the harness/work boundary.

## Recommendation and minimal contract

The following are Hull proposals, not guarantees inherited from the references.

1. **One owner per active seat run.** A headless runtime accepts start, continue, cancel and tool-result inputs and emits typed run events. It does not own windows, keyboard input, missions or seat topology. Fence writes by run/owner generation so an old occupant cannot complete a successor's run. Basis: jcode's session lease and interrupt epoch [J1], and Goose's explicit session-manager boundary [G1].
2. **One normalized tool-effect boundary.** Validate the complete call, check current authorization, record intent, then execute. Record the result against the same call ID. Mark uncertain outcomes explicitly after interruption. Never automatically replay an externally consequential command just because no result was recorded. Basis: Codex's explicit approval payload [C1] and OpenRig's atomic typed transition history [O1]. This is not a distributed exactly-once promise.
3. **Live output is not durable truth.** UI subscribers may coalesce text deltas. Committed tool calls/results, usage and terminal run state must remain ordered and recoverable even if a view disconnects. Cancellation must stop new provider/tool dispatch and settle outstanding operations into known or uncertain states. Basis: Rig's provisional-versus-committed stream semantics [R1] and jcode's turn-loop and cancel handling [J1]. Do not surface hidden provider reasoning as ordinary transcript content.
4. **Resume from operational state plus authored files.** Persist project/seat/run IDs, task and tool position, provider/model selection, usage, checkpoint references and unresolved effects. Reconstruct current instructions from project files. Conversation records remain useful evidence and provider context, but are not the sole source of obligations. Basis: jcode's journal [J2] and Codex's rollout separation [C2], with OpenRig's typed obligations [O1].
5. **Port selectively.** Keep provider adapters, tool execution, state storage and event consumers behind Hull-owned interfaces. First evaluate whether a small Rig component actually eliminates code, then select a stable version if justified. Do not run Rig, Goose and jcode runtimes together. Basis: the separable Goose managers [G1] and Rig's current crate boundaries [R2], plus GOAL.md's single-architecture requirement.

## Verification required in slice 03

- Execute a real local tool through a streamed turn and verify the matching persisted call/result and visible output, not just an in-memory event mock.
- Cancel during provider streaming, tool wait and at the loop boundary. A newly fired cancel must survive a stale reset, and cancellation must not launch another request.
- Interrupt between effect intent, execution and result persistence. Resume must reconcile or flag uncertainty without repeating the external effect blindly.
- Kill and restart the process, then recover the same obligation and checkpoint from files plus store. A stale owner must fail its next write.
- Disconnect/reconnect a UI subscriber while output is streaming. Durable result order and final usage must match the run record.
- Run `cargo fmt`, `cargo clippy -- -D warnings` and `cargo test` once Rust code exists. No Rust product exists in this research change, so these are future acceptance checks, not claimed passes.

## UI, licence and uncertainty

No new harness screen is designed here. Seat visibility, takeover and provider feedback belong to their dedicated research files. The harness must expose states those views can faithfully render, without letting UI lifecycle control execution ownership.

No source was copied in this research. Any later adapted MIT or Apache-2.0 code needs its original attribution and licence/NOTICE treatment in `docs/PROVENANCE.md`. Public links below are pinned where code behavior is asserted. Some inspected jcode/OpenRig source revisions are local working-tree-only commits, and those worktrees contain uncommitted edits. This document does not cite those mutable files: local observations were rechecked against the public owner-fork revisions linked below, and the public revisions are the citation baseline. No benchmark, macOS integration run, permission-hardening audit or Rust dependency compatibility test was performed.

[J1]: https://github.com/tayoonabule/jcode/blob/9aad73a2ce973c0c9e3be575b6e77cad317b5055/crates/jcode-agent-runtime/src/lib.rs "jcode owner fork pinned at public revision; MIT"
[J2]: https://github.com/tayoonabule/jcode/blob/9aad73a2ce973c0c9e3be575b6e77cad317b5055/crates/jcode-base/src/session/journal.rs "jcode session journal at public pinned revision"
[G1]: https://github.com/aaif-goose/goose/blob/7143dddf732be1b259f2fde83f225b44d10caf71/crates/goose/src/agents/agent.rs "Goose Agent, Apache-2.0"
[C1]: https://github.com/openai/codex/blob/c7234c1174b27d9c55199fba0d546dc27d1b0415/codex-rs/core/src/tools/approvals.rs "Codex tool approvals, Apache-2.0"
[C2]: https://github.com/openai/codex/blob/c7234c1174b27d9c55199fba0d546dc27d1b0415/codex-rs/core/src/rollout.rs "Codex rollout adapter"
[R1]: https://github.com/0xPlaygrounds/rig/blob/65aec1ffd8d3545596cdbce15962a2724dbeac74/crates/rig-agent/src/agent/streaming.rs "Rig committed stream items, MIT"
[R2]: https://github.com/0xPlaygrounds/rig/blob/65aec1ffd8d3545596cdbce15962a2724dbeac74/README.md "Rig current architecture"
[O1]: https://github.com/tayoonabule/openjig/blob/e69be7b8bd72daefda1cc638d7d0c30fba8b07d3/packages/daemon/src/domain/queue-transition-log.ts "OpenRig owner fork pinned at public revision; Apache-2.0"
