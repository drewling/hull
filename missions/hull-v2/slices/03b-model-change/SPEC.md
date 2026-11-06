---
id: OPR.99.0.18.3b
slice: 03b-model-change
mission: hull-v2
status: planned
stage: planned
created: 2026-10-26
intent: "Change a seat's provider/model at its turn boundary without interrupting work."
depends_on: ["OPR.99.0.18.3"]
---

# Slice 03b: Model change applies at the end of the seat's turn

After 03, before 04. Reuse the existing provider/model picker, Runtime, transcript and one-switch autonomy. This is the only manual team-setting control.

## Observable requirements

1. **Apply at a turn boundary.** A busy seat records a pending selection; the admitted turn, its tool rounds and bounded landing keep their pinned route. An idle seat applies its selection before the next admission. A terminal interrupted run is not revived to apply a setting.
2. **Show current and pending state.** The picker shows the current route and the route selected for the next turn, plus explicit unavailable/error states. A newer selection replaces the pending one; selecting the current route clears it. Missing routes or credentials never cause a silent fallback.
3. **Persist without races or loss.** Serialize applying the setting with next-run admission. Record requested, applied, superseded or failed outcomes through existing events/receipts and preserve pending state across app/helper restarts. A run retains its immutable route and usage attribution. Failed application leaves the last valid current route and allows correction.
4. **Preserve existing controls.** A model change does not unpause delivery, reset limits, dispatch held work or repeat a side effect. App and headless host share the same seat selection. No new table or crate is presumed. Tayo decided on 6 Nov 2026 to remove seat take-control and hand-back mode; the removal is not yet shipped. Until then, existing controls remain in force.

## Proof contract

- [x] The user-visible behavior: during one real tiny run, the old model finishes the admitted turn; the next run uses the new selection with correct usage attribution. See `PROGRESS.md` for the 6 Nov scratch App run.
- [x] Ordinary checks only: terminal harness shutdown cancels the active run and admits no Stop-hook continuation. Use normal checks, review and UI evidence, with no new gate.
