# Progress: Doing the work

State 2026-10-24: in progress.

## Built

- Core and Store: work, decisions, routines and occurrences, execution admission, replay and fencing.
- Runtime: routed decision commands and reads, work routing with User-only acceptance, routine scheduler boundary (awake-only, catch-up coalescing, Jiff named zones).
- App: native decisions inbox (list and detail, typed answer outcomes, Retry on unknown commit, notices).
- App: New Work composer model and GPUI view module with per-project drafts, plain-text Run now routing, auto or eligible-seat assignment, and visible Schedule-unavailable state. Runtime submission retains the same command ID on retry and reports confirmed task identity. AppShell mounts the composer on Cmd-N, preserves drafts on close, and shows a notice only after confirmed start.

## Next, in order

1. Inbox per ia.md: grouped by project, count in the sidebar, J/K, Accept on Enter, Snooze.
2. Routine API: create, edit, pause, delete, run-now, and next-run preview with persisted Runtime/Store behavior and tests.
3. Routines screen: list per project, New, Run now, Pause, Edit, next-run preview.
4. End-to-end proof in the release app: ad-hoc task and a mission slice complete, one-tap answer continues the seat, a routine wakes a dormant seat.
