---
title: Hull architecture contract
created_at: 2026-10-21
kind: architecture_draft
---

# Hull architecture contract

**Draft for slice 02, not an implementation or acceptance claim.** Product contract unchanged: [GOAL.md](../../GOAL.md) is authoritative. This draft may advance while slice 01 research is being reviewed, but no foundation implementation should begin until the architecture ADRs are accepted and merged.

## Shape and scope

One Rust application owns a headless execution runtime and a native viewport. An in-process typed boundary is sufficient for v1. Do not add localhost RPC, distributed coordination, a plugin host or a sync system merely to separate the UI from execution. Durable domain records and authored project files survive the viewport. A later transport can adapt the same commands and events without becoming a second source of truth.

Six crates are sufficient for the initial workspace. Names below are proposed architecture, not existing code. Slice 02 may create empty crates through a separately assigned implementer. Slice 03 fills the foundation, not later feature subsystems.

| Crate / proposed path | Owns | Internal dependencies | Must not own |
| --- | --- | --- | --- |
| `hull-core`, `crates/core` | Typed IDs, project/seat/run context, provider-neutral messages, lifecycle/value types and event envelopes | None | GPUI, SQL, network clients, executable policy or framework handles |
| `hull-store`, `crates/store` | SQLite transactions, migrations, owner fences, durable event cursor and artifact/checkpoint reconciliation | `hull-core` | Rendering, provider calls, autonomous execution |
| `hull-providers`, `crates/providers` | Normalized provider requests/streams, capabilities, error classes and usage conversion | `hull-core` | Task routing, authorization, replaying tools or changing owner policy |
| `hull-mcp`, `crates/mcp` | MCP client sessions, negotiation, transport lifecycle and normalized tool descriptors/results | `hull-core` | Unconditional execution approval, inbox policy or durable work ownership |
| `hull-runtime`, `crates/runtime` | Seat/run supervisor, harness turn loop, cancellation, tool-effect authorization/dispatch and command/query service | Core, store, providers, MCP | GPUI or interpretation of UI focus as authorization |
| `hull-app`, `crates/app` | macOS entry point, GPUI views, command palette, view projections and OS integration adapters | Core, runtime | Direct SQL writes, provider SDK sessions, a separate queue or authoritative obligations |

This direction is an original Hull design informed by [toolkit research](../research/toolkit.md), preliminary harness/domain findings and the project goal. It is not a claim that a source project uses this exact graph. Use existing crates/modules rather than splitting each interface into a crate. Scheduler, user model, away briefing and voice are documented future capabilities, not empty crates to create now.

The lead approved this six-boundary skeleton on 2026-10-21. Six is a ceiling for the initial shape, not a target to defend. Merge a crate into its consumer if implementation gives it no second consumer. Do not retain a single-consumer wrapper merely to mirror this table. Record any collapse in ADR 0001 and keep dependency direction intact.

```mermaid
flowchart TB
    App[hull-app viewport and OS adapters] --> Runtime[hull-runtime supervisor and harness]
    App --> Core[hull-core value contracts]
    Runtime --> Store[hull-store]
    Runtime --> Providers[hull-providers]
    Runtime --> MCP[hull-mcp]
    Runtime --> Core
    Store --> Core
    Providers --> Core
    MCP --> Core
```

## Contracts and ADRs

- [Domain and authority](domain.md): optional missions/slices, task/obligation distinction, seat ownership and later entities.
- [Durability and runtime events](durability-and-events.md): accepted commands, restart, effect uncertainty, snapshots and event cursors.
- [Validation and phase mapping](validation.md): requirements 1 to 13, concrete future checks and prerequisite joins.
- [ADR 0001](../adr/0001-runtime-and-domain-boundaries.md): one runtime and one project-scoped work contract.
- [ADR 0002](../adr/0002-file-first-durability.md): files for authored intent, SQLite for operational truth.
- [ADR 0003](../adr/0003-effects-and-provider-fallback.md): owner fencing and safe fallback around uncertain effects.
- [ADR 0004](../adr/0004-gpui-viewport.md): GPUI isolation and conditional adoption.
- [ADR 0005](../adr/0005-mcp-client-boundary.md): MCP version negotiation without protocol-shaped product state.
- [ADR 0006](../adr/0006-native-dependencies-and-voice.md): Rust-owned architecture with isolated native engines.

## Research inputs and remaining acceptance

All slice 01 inputs are now merged and reconciled: toolkit PR #1, UX PR #2 at `05444ab`, six integration/lifecycle studies PR #3 at `eb1e7af`, source map PR #4 at `21712ab`, and harness/domain/user-model PR #5 at `e014de3`. Their researched mechanisms inform these original Hull contracts, not inherited runtime guarantees. [Validation](validation.md) separates completed document joins from unresolved dependency/build/native acceptance. Protocol/version hints were independently checked against primary documentation, not treated as compiled compatibility.

[Source map](../research/sources.md) establishes required study/port baselines: owner-fork jcode `9aad73a2ce973c0c9e3be575b6e77cad317b5055` and OpenRig/openjig `e69be7b8bd72daefda1cc638d7d0c30fba8b07d3`. Implementation re-reads those committed files, not dirty local HEADs. Domain and ADR evidence uses this baseline, preserving the root DECISIONS.md pin decision.

Terminal ownership is explicit: runtime owns PTY/process and trusted input, store owns durable output references, app owns emulator/rendering/focus. See [terminal contract](domain.md#terminal-pty-and-transcript-ownership). No tmux transport or separate terminal runtime is imported.

The project decision commits to thin native inference FFI behind a trait while Hull's own code stays Rust. Fix the selected implementation rather than carrying an alternative escape path. It also makes Omnigel/Crews/Instant-SME concept-only until reuse rights are established. These are project constraints, not new permissions to copy dependencies or incur costs. [DECISIONS.md](../../DECISIONS.md), [PROVENANCE.md](../PROVENANCE.md).

## Non-goals

No plugin system, mobile service, remote authentication, cloud sync, graph database, browser frontend or multiple harnesses. Do not copy Zed application code. Do not import the Omnigel bundle's source or text. Record actual permissive source ports and required notices in provenance when implementation occurs. A functioning future extension point is a small application boundary, not a speculative extensibility framework.
