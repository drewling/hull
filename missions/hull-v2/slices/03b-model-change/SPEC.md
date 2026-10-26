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

After 03, before 04. This is the one manual team-setting control: the existing UI model picker requests a provider/model change, rather than mutating an active provider session. Same Runtime, transcript and one-switch autonomy, no new approval flow.

## Observable requirements

1. **Request now, apply at the boundary.** Picking a configured provider/model for a busy seat records a pending selection and leaves its current turn, tool continuations and bounded landing on the admitted route. Here a turn is the whole admitted Generate/run conversation, not one streamed chunk or one tool round. An idle seat applies the selection before its next admission. A terminal interrupted run is not revived to apply a setting.
2. **The picker tells the truth.** Show the current model and "After this turn: <model>" while pending, plus explicit unavailable/error states. A newer selection replaces the pending one; selecting the current model clears it. Reuse the same picker and keyboard path, not a second settings screen. Invalid credentials or missing routes do not silently switch to another provider.
3. **No race or lost selection.** Runtime serializes pending-setting application with the next run admission, records request/applied/superseded or failed outcome through existing seat events/receipts, and preserves it across app/helper restarts. A run already admitted keeps its immutable route and usage attribution. Pending failure is visible, never a successful apply; retain the last valid current setting and allow correction through the picker.
4. **Existing controls still win.** Changing model does not release human control, unpause delivery, reset a turn/cost cap, dispatch held work or repeat a side effect. App and headless host consume the same seat setting. No new table or crate is authorized; bring any such need to main-lead first.

## Build seam

Reuse Runtime `Generate`/`GenerateRoutes` route admission, immutable attempts, `host_config.rs` configured routes, existing seat aggregate/event/receipt storage and the app's picker adapter. Add a focused pending-setting facade/projection where missing; it does not exist merely because this SPEC names the behavior. Learn the pending-selection idea from Jcode's `pending_model_switch` in `crates/jcode-tui/src/tui/app/inline_interactive.rs` and `remote.rs`, then implement Hull's own durable boundary. Do not copy its code or assume a UI field alone establishes durability.

## Proof contract

- [ ] Change provider/model during one real tiny run: old model finishes that turn, picker shows pending, next admitted run uses the new model with correct usage attribution.
- [ ] Repeated picks, idle selection, invalid route, restart and boundary/admission race have honest outcomes with no lost setting, duplicate run or cancelled active turn.
- [ ] Human control and existing harness stops remain intact. Existing local checks, review and UI evidence apply, no new gate.
