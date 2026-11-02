# Slice 03b progress

## Current state

Runtime and Store persist current/pending routes and apply selections at the next admission boundary. The App picker uses the shared facade, distinguishes local saved-session state from provider access, and has light/dark persistence evidence. Restart and race regressions cover exact saved-route recovery. Local UI evidence does not prove a model call used the selected route.

Store now exposes `fail_pending_seat_model_change`: it CAS-checks the exact pending target and revision, retains it as failed provenance, preserves the current route, and receipt-replays a distinct failure command. Release no longer promotes a pending route before Runtime validates it; the next validated admission applies it atomically, while a failed pending target remains unapplied. Runtime integration remains in progress. The PR review fix and its checks are pending.

## Open gaps

- Focused picker, persistence and wake checks now cover a saved explicit route with no host default and no legacy route forwarded to wake dispatch; all three focused tests pass. Independent review of the remaining picker/wake outcomes is still open.
- Run one tiny real turn on the old route, select a new route, then verify the next turn and both usage attributions.
- Complete honest outcomes for repeated/idle picks, unavailable routes, restart and admission races. No isolated model route is approved, so do not use owner credentials or claim real-model acceptance.
- All SPEC proof boxes remain open.
