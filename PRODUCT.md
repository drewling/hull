# Hull product context

<!-- impeccable:product-schema 1 -->

Derived 2026-10-21 from [GOAL.md](GOAL.md), accepted ADRs and the lead's explicit documentation approval. **GOAL.md remains the product source of truth.** This file summarizes intent, not delivered capabilities or a visual system.

## Platform

Native macOS desktop first. Fully Rust application and harness, no web shell. Accepted native dependencies follow [ADR0006](docs/adr/0006-native-dependencies-and-voice.md).

## Users and purpose

The owner wants to run coordinated teams of AI agents without reconstructing work across terminals. Hull combines the harness, team coordination, project work, every-seat visibility and human takeover in one fast, lightweight application. The primary communication path is through one advisor-facing decision inbox, with origin and project context retained.

## Product principles

- Projects are required. Missions and slices are optional structure, not ceremony required for small tasks.
- One coherent architecture and operational history. Authored intent and compact context remain readable, while SQLite owns operational transitions and effect receipts.
- Keyboard-first, fast startup and responsive use, with the quality bar set by Zed and Zeron. These are goals, not measured performance claims.
- Show what each seat is doing and make human takeover explicit. Input protection and execution quiescence are real runtime state, not inferred from focus.
- Preserve continuity across restart, dormancy and handoff without blindly replaying uncertain external effects.

## Scope and evidence

The ordered [mission](missions/hull-v1/SPEC.md) covers foundation, native seat view, work/inbox/scheduling, user model, autonomy and voice. A plan or scaffold is not evidence that those features ship. Acceptance follows each slice SPEC, independent review and real integrated checks. Not built now, planned later per GOAL: a deep plugin system, keeping clean extension points, and phone remote access, with inbox and notifications designed for later remote delivery.

[ADR0002](docs/adr/0002-file-first-durability.md) limits v1 scheduling to a running coordinator on an awake machine, with due-work reconciliation on next launch/resume. No LaunchAgent is installed. The unattended-wake gap remains REVISIT.

## Visual authority and open decisions

Product conflicts resolve to GOAL.md. Visual conflicts resolve to the accepted slice 04 U2a brief, extended explicitly by later surface briefs. No colors, typography or component values are invented here. Brand voice and personality are **not yet decided**. Preserve plain wording and the repository's no-em-dash copy rule.

**TODO, 2026-10-21, design.designer:** publish and obtain acceptance for U2a's brief before native styling or visual acceptance. The [slice 04 plan](missions/hull-v1/slices/04-ui-and-seat-view/PLAN.md) names the gate. No accepted brief or root DESIGN.md exists on the inspected main yet. After slice 04 ships, the designer records the shipped visual system in root DESIGN.md using /impeccable document. Until then an accepted U2a brief is the visual authority, not an absent document or this product summary.
