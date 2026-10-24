# Progress: Doing the work

State 2026-10-24: in progress.

## Built

- Core and Store: work, decisions, routines and occurrences, execution admission, replay and fencing.
- Runtime: routed decision commands and reads, work routing with User-only acceptance, routine scheduler boundary (awake-only, catch-up coalescing, Jiff named zones).
- App: native decisions inbox with project grouping, exact unanswered count projection, J/K navigation, conservative Enter acceptance, and session-local Snooze with toast and Undo. Session snooze resets on restart; persisted snooze remains a follow-up.
- App: New Work composer model and GPUI view module with per-project drafts, plain-text Run now routing, auto or eligible-seat assignment, and visible Schedule-unavailable state. Runtime submission retains the same command ID on retry and reports confirmed task identity. AppShell mount, Cmd-N, selection/toast, and visual capture follow in the UI integration PR.

## Next, in order

1. Mount and wire New Work composer (Cmd-N, project and seat selection, confirmed-start selection/toast, and ui-capture).
2. Routines screen: list per project, New, Run now, Pause, Edit, next-run preview.
3. End-to-end proof in the release app: ad-hoc task and a mission slice complete, one-tap answer continues the seat, a routine wakes a dormant seat.
