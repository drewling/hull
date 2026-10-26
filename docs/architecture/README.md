# Hull architecture

One Rust app: a headless runtime plus a GPUI viewport, in process. Seven workspace crates. Each crate README maps its source entry points and ownership.

A separate headless `hull` process may run the one operator for staffing, repairs and app restart on the same SQLite store, using the same harness, commands, events and ownership fences, not a second harness or service.

| Crate | Owns | Depends on | Must not own |
| --- | --- | --- | --- |
| `hull-core` | Typed IDs, project/seat/run context, messages, lifecycle values, events | none | GPUI, SQL, network |
| `hull-store` | SQLite transactions, migrations, owner fences, event cursor | core | Rendering, provider calls |
| `hull-providers` | Normalized provider requests and streams, auth, fallback, cost | core | Task routing, authorization |
| `hull-mcp` | MCP sessions, negotiation, transports, tool descriptors | core | Execution approval, inbox policy |
| `hull-runtime` | Seat and run supervisor, harness loop, cancellation, tool effects, PTY, command and query facade | core, store, providers, mcp | GPUI, treating UI focus as authority |
| `hull-app` | macOS app, GPUI views, palette, projections, OS integration | core, runtime | SQL writes, provider sessions, its own queue |
| `hull-voice` | Local speech engine and microphone capture behind core's `Transcriber` seam | core | Agent execution, model downloads |

`hull-app` must use `hull-runtime` for Store- or provider-backed operations and their request/result types. Its direct dependencies remain `hull-core` and `hull-runtime`; it must not depend on `hull-store`, `hull-providers`, or `hull-mcp`, including for test fixtures when an equivalent Runtime-owned type is available. Runtime public exports are the app boundary, not permission for views to own persistence or provider sessions.

`crates/voice` holds the local speech engine adapter behind the core `Transcriber` seam.

Source guides: [core](../../crates/core/README.md), [store](../../crates/store/README.md), [providers](../../crates/providers/README.md), [mcp](../../crates/mcp/README.md), [runtime](../../crates/runtime/README.md), [app](../../crates/app/README.md), [voice](../../crates/voice/README.md).

The dependency table describes intended boundaries. App's direct Store and provider test dependencies remain an explicit A1 cleanup in the [quality pass](../../missions/hull-v2/QUALITY-PASS.md), not a completed refactor.

## Contracts

- [Domain](domain.md): projects required, missions and slices optional, task vs obligation, seat ownership.
- [Durability and events](durability-and-events.md): one SQLite store is operational truth; commands, restart, effect uncertainty, cursors.
- [Terminal](terminal.md): runtime owns PTY and trusted input, app owns rendering and focus.
- [Decision runtime](decision-runtime.md), [Routine scheduler](routine-scheduler.md), [User model](user-model.md), [Autonomy](autonomy.md), [Voice](voice.md).

## Rules

- Effects persist before they run. Fallback retries generation, never a completed or unknown effect.
- Store is synchronous; Runtime owns the async boundary on one Tokio runtime.
- No plugin host, sync service, localhost RPC or second harness. Never copy Zed app code.

```mermaid
flowchart TB
    App[hull-app] --> Runtime[hull-runtime]
    App --> Core[hull-core]
    Runtime --> Store[hull-store]
    Runtime --> Providers[hull-providers]
    Runtime --> MCP[hull-mcp]
    Runtime --> Core
    Store --> Core
    Providers --> Core
    MCP --> Core
    Voice[hull-voice] --> Core
```
