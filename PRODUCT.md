# Hull product context

<!-- impeccable:product-schema 1 -->

A summary of [GOAL.md](GOAL.md) and [GOAL-V2.md](GOAL-V2.md), the product sources of truth. Implementation and acceptance status lives in [missions/](missions/).

## Platform

Native macOS desktop first. Fully Rust application and harness, no web shell. Native engines (SQLite, sherpa-onnx) sit behind Rust boundaries.

## Users and purpose

Hull is a native project workspace for AI agent teams. The owner inspects work and messages seats. The lead delegates through project leads to seats. The operator handles staffing and repairs. Hull also provides reusable skills and commands, lifecycle hooks, and sourced web research.

## Product principles

- Projects are required. Missions and slices are optional structure, not ceremony required for small tasks.
- One coherent architecture. Authored intent stays readable; SQLite holds operational state.
- Keyboard-first, fast startup and responsive use, with the quality bar set by Zed and Zeron. These are goals, not measured performance claims.
- Show what each seat is doing and let the owner message any seat like a normal chat. A mid-run message goes in for the seat's next turn, and automatic messages never touch an unsent draft.
- Hull runs long-lived agent teams. Keep a swarm running: restart, handoff and many seats must just work. Anything that gets in the way of that is cut.

## Scope

Hull brings project work, seat activity, an inbox, scheduling, user preferences, autonomy, and voice into one workspace. Deep plugins and phone access are outside scope. Scheduling runs while Hull is open and the Mac is awake.

## Visual authority

Product conflicts resolve to GOAL.md and GOAL-V2.md. UX and screens resolve to [docs/design/ia.md](docs/design/ia.md). The bar is Zed for general chrome and Zeron for agent surfaces. Plain wording, no em dashes.
