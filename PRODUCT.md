# Hull product context

<!-- impeccable:product-schema 1 -->

A summary of [GOAL.md](GOAL.md), which remains the source of truth.

## Platform

Native macOS desktop first. Fully Rust application and harness, no web shell. Native engines (SQLite, sherpa-onnx) sit behind Rust boundaries.

## Users and purpose

Hull V1 is a native project workspace where the owner inspects and messages seats, follows durable work, and answers project decisions in one inbox. V2 aims to extend that same harness so Hull's lead delegates through project leads to seats and one same-store operator handles staffing and repairs, alongside reusable skills and commands, lifecycle hooks, and sourced web research. Some V2 increments have shipped, but no V2 slice has passed acceptance. See [V2 progress](missions/hull-v2/PROGRESS.md).

## Product principles

- Projects are required. Missions and slices are optional structure, not ceremony required for small tasks.
- One coherent architecture. Authored intent stays readable; SQLite holds operational state.
- Keyboard-first, fast startup and responsive use, with the quality bar set by Zed and Zeron. These are goals, not measured performance claims.
- Show what each seat is doing and let the owner message any seat like a normal chat. A mid-run message goes in for the seat's next turn, and automatic messages never touch an unsent draft.
- Preserve continuity across restart, dormancy and handoff without blindly replaying uncertain external effects.

## Scope

The [mission](missions/hull-v1/SPEC.md) covers seat view, work and inbox and scheduling, user model, autonomy and voice, on a finished foundation. Not built now: a deep plugin system and phone remote access, with clean extension points and an inbox designed for later remote delivery. Scheduling runs while Hull is running and the Mac is awake.

## Visual authority

Product conflicts resolve to GOAL.md. UX and screens resolve to [docs/design/ia.md](docs/design/ia.md). The bar is Zed for general chrome and Zeron for agent surfaces. Plain wording, no em dashes.
