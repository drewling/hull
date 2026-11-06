# Hull product context

<!-- impeccable:product-schema 1 -->

A summary of [GOAL.md](GOAL.md), which remains the source of truth.

## Platform

Native macOS desktop first. Fully Rust application and harness, no web shell. Native engines (SQLite, sherpa-onnx) sit behind Rust boundaries.

## Users and purpose

The owner wants to run coordinated teams of AI agents without reconstructing work across terminals. Hull combines the harness, team coordination, project work, every-seat visibility and direct seat chat in one fast, lightweight application. The primary communication path is the main Hull chat: the Hull lead acts as the owner's PM across every project, with the operator as its sidekick for staffing and repairs. It passes instructions to project leads and seats and brings results back. Project leads and seats can also be talked to directly. Questions that need the owner land in one decision inbox, with origin and project context retained.

## Product principles

- Projects are required. Missions and slices are optional structure, not ceremony required for small tasks.
- One coherent architecture and operational history. Authored intent and compact context remain readable, while SQLite owns operational transitions and effect receipts.
- Keyboard-first, fast startup and responsive use, with the quality bar set by Zed and Zeron. These are goals, not measured performance claims.
- Show what each seat is doing and let the owner message any seat like a normal chat. A mid-run message goes in for the seat's next turn, and automatic messages never touch an unsent draft.
- Preserve continuity across restart, dormancy and handoff without blindly replaying uncertain external effects.

## Scope

The [mission](missions/hull-v1/SPEC.md) covers seat view, work and inbox and scheduling, user model, autonomy and voice, on a finished foundation. Not built now: a deep plugin system and phone remote access, with clean extension points and an inbox designed for later remote delivery. Scheduling runs while Hull is running and the Mac is awake.

## Visual authority

Product conflicts resolve to GOAL.md. UX and screens resolve to [docs/design/ia.md](docs/design/ia.md). The bar is Zed for general chrome and Zeron for agent surfaces. Plain wording, no em dashes.
