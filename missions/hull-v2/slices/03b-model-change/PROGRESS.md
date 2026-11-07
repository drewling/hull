# Slice 03b progress

## Current state

Runtime and Store persist current/pending routes and apply selections at the next admission boundary. The App picker uses the shared facade, distinguishes local saved-session state from provider access, and has light/dark persistence evidence. Restart and race regressions cover exact saved-route recovery. The 6 Nov real App smoke below shows a response after selecting Luna; it does not establish both turns' usage attribution.

Real boundary proof (6 Nov 2026, shared dev `hull-app` SHA-256 `6e76e5fce42a62ae29f5e3cdf40c05bf585c7d0d200e933b490355d6f2e696f6`, offscreen scratch data, OpenRouter process-only credential, low effort): a `hi` turn started on Haiku 5.5 at 17:17:07.426Z. The picker saved Luna as pending at 17:17:07.908Z while Haiku remained current. Haiku completed at 17:17:09.580Z. Luna was applied at the next admission at 17:17:33.072Z, and the next tiny turn completed at 17:17:40.020Z. Stored provider-reported usage attributed Haiku 11,365 input and 53 output tokens to the old attempt and Luna 17,443 input and 324 output tokens to the next attempt. Scratch frames are under `~/.jcode/scratch/model-change-03b-1793981680/boundary2/`. This proves the real boundary and usage case, not harness shutdown.

Stop observation (6 Nov 2026, shared dev `hull-app` SHA-256 `6bf812b0e4e6acc5cb96aab66652aecca6080d08acf65737ced473007302e519`, offscreen scratch data, OpenRouter process-only credential, Luna low): `hi` began at 17:24:14.780Z, Haiku was selected pending at 17:24:15.580Z, and pressing Stop cancelled the run and attempt at 17:24:16.596Z and 17:24:16.597Z. The seat remained idle in the 12-second capture. Frames are under `~/.jcode/scratch/model-change-03b-1793981680/controlstop/`. This is the user Stop path only, not the separate harness-shutdown check.

The existing Runtime check `hooks_acceptance::terminal_harness_shutdown_does_not_admit_a_stop_continuation` verifies that `ShutdownMode::CancelActive` cancels an active generation and admits no Stop-hook continuation. PR #1948's green Rust CI ran the ordinary workspace checks. This is a separate harness-shutdown check, not a pending-model-change scenario. Tayo decided on 6 Nov 2026 to remove seat take-control and hand-back mode; the removal is not yet shipped, and existing controls remain in force until then.

Store now exposes `fail_pending_seat_model_change`: it CAS-checks the exact pending target and revision, retains it as failed provenance, preserves the current route, and receipt-replays a distinct failure command. Release no longer promotes a pending route before Runtime validates it; the next validated admission applies it atomically, while a failed pending target remains unapplied. Runtime integration remains in progress. The PR review fix and its checks are pending.

Real App smoke (6 Nov 2026, shared dev `hull-app` `c41db6c4`, normal data directory, disposable project): after a prior Haiku reply, the Lead's picker was changed to `gpt-6-luna` and one `hi` was sent. During the turn, the App showed `openai-siwc / gpt-6-luna` and marked List Seats and List Missions done. It returned “Hi! What can I help you with?” and the Lead became idle. No Keychain prompt appeared. This demonstrates a response after selecting Luna, but the UI did not show effective effort or usage attribution. It does not prove an in-flight old-route turn finishing across a model change, nor the other Slice 03b proof requirements.

App scratch attempt (4 Nov 2026, approved scratch/auth setup, capture `capture-20261104-2242`): `picker-luna-selected.png` showed `gpt-6-luna` saved for the next turn, and `prompt-ready.png` showed `hi`. `after-luna-run.png` showed Failed with `hi` still in the composer. The stored attempt was run `01a1a8bb-3eba-7141-bbff-eda34d96f0d1`, attempt `01a1a8bb-3eba-7141-bbff-edaa30b9c925`, route `openai-main / gpt-6-luna`, status `Unknown`, terminal reason `failed`, tokens null. This proves route selection and a failed attempt only. The scratch App log contained one redacted `authentication` failure-class event and Hull's generic "could not verify the provider sign-in" message. This supports an authentication-category failure, but does not distinguish missing or rejected local sign-in from upstream auth rejection. Raw source/error text is intentionally excluded. The run does not prove a successful answer, ProviderReported usage, or an admitted old-route turn finishing after the picker change. No SPEC box is ticked.

## Open gaps

- Unconfirmed UI observation on shared dev `c6e5723c`: the read-only Add Project Accessibility query timed out at 20 seconds. This does not establish an app hang, project creation or registered-project change, and provides no model/auth result or completed Slice 03b proof.
- [x] Saved-route wake review ([core-impl-3]): explicit seat route dispatch succeeds with no host default and no route/source forwarded by the wake caller. Verified by `cargo fmt --check` and `cargo test -p hull-runtime --lib tests::wake_scheduling::wake_uses_saved_seat_route_without_host_default_or_forwarded_route` (1 passed).
- Finish the independent integrated review and remaining picker/wake checks; the saved-route/no-default wake case above is covered.
- [x] Run one tiny real turn on the old route, select a new route, then verify the next turn and both usage attributions.
- Complete honest outcomes for repeated/idle picks, unavailable routes, restart and admission races. The 6 Nov smoke produced a response after selecting Luna, but does not establish the full route-change and usage proof.
- The ordinary-checks SPEC proof box is covered by the existing harness-shutdown check and the real user Stop observation above.

## Spec sections for UI proof (design-designer, 6 Nov 2026)

- Pending model change shown in the picker: `docs/design/screens/seat-view.md` "Screen header" (model in row 2). The spec does not yet describe a pending state, ask design-designer before building it.
