# Slice 02 report: architecture and domain model

Date: 2026-10-21. Author: main.lead. Status: closed. ADRs accepted in PR #13. Residual P3: some ADR bodies still say "Proposed decision" and the architecture README kind is still architecture_draft.

## Outcome

Architecture, domain model, durability and event contracts, a GOAL 1 to 12 validation map and six ADRs are on `main` (PR #6). A six-crate Cargo workspace (core, store, providers, mcp, runtime, app) builds on pinned Rust 1.99.1 (PR #12). macOS CI runs fmt, clippy `-D warnings`, tests and doctests, and a QA test plan maps each slice to checks (PR #8).

## What was verified

- Independent review of PR #6 against GOAL.md and the research. Gaps caught and fixed before merge: local-only pins, a stale join ledger, no owner for the terminal/PTY seat view, a missing rig/team entity.
- PR #12: reviewer ran fmt, clippy, tests and the binary locally. GitHub CI passed on the PR, and this was the first real (non-no-op) CI run: 22 seconds on macOS.
- PR #8: reviewer ran the guard logic locally and found it fail-open. It was fixed, SHA-pinned, and later removed in the workspace PR as planned.

## What was not verified

- The crates are empty. No runtime, durability or crash-safety claim exists yet.
- Branch protection is unavailable on this private plan (403), so CI is advisory. Green CI plus a reviewer verdict is enforced by process (`DECISIONS.md`).
- ADR dispositions are accepted (PR #13) with open gates retained: SQLite crate, awake-only scheduling, effect reconciliation, GPUI native gate, MCP SDK validation, zero C/C++ REVISIT.

## Known gap carried forward

Schedules run only while the app is running, with catch-up on next launch, and there is no LaunchAgent in v1. GOAL items 7 and 10 imply unattended wake. Logged as REVISIT in `DECISIONS.md` and ADR 0002. The reviewer suggested evaluating a macOS power assertion.

## Next

Slice 03 started in parallel: core.impl on hull-core and hull-store, design.architect on foundation interfaces and a task plan, core.qa on acceptance tests first.
