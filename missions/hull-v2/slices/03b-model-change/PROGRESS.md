# Slice 03b progress

## Current state

Runtime and Store persist current/pending routes and apply selections at the next admission boundary. The App picker uses the shared facade, distinguishes local saved-session state from provider access, and has light/dark persistence evidence. Restart and race regressions cover exact saved-route recovery. Local UI evidence does not prove a model call used the selected route.

Store now exposes `fail_pending_seat_model_change`: it CAS-checks the exact pending target and revision, retains it as failed provenance, preserves the current route, and receipt-replays a distinct failure command. Failed pending targets cannot be applied at admission or turn boundaries. Runtime integration remains in progress. The focused regression, strict Store Clippy, and full Store tests passed on the pre-merge feature head (503c5c4e); normal staging-batch validation on the current candidate remains pending.

## Open gaps

- Finish independent integrated review and remaining picker/wake checks, including saved seat routes without host defaults or global defaults forwarded.
- Run one tiny real turn on the old route, select a new route, then verify the next turn and both usage attributions.
- Complete honest outcomes for repeated/idle picks, unavailable routes, restart and admission races. No isolated model route is approved, so do not use owner credentials or claim real-model acceptance.
- All SPEC proof boxes remain open.
