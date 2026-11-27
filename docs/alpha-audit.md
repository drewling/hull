# Hull first version: remaining work

This is the one list of work left before Hull's first version. `GOAL.md` defines the product, `DECISIONS.md` holds binding calls, and the live FigCraft "Hull · Product design" document (`/Users/light/Documents/Hull-design/Hull · Product design.figcraft`) is the UI spec. Finished items, old measurements and the earlier audit prose live in Git history (last full version: `b49cbe83a:docs/alpha-audit.md`). The 24 November machinery list (families B and C) was reconciled on `b49cbe83a`: each entry is done or kept because it protects GOAL behavior or an invariant below; only the remaining Runtime facade cut stays, as P2-15.

## Rules

1. Each item names an owner, the concrete change and a done condition. Check current main before starting; keep PRs cohesive and delete what they replace, including tests that pin removed code.
2. Remove an item when its implementation lands on main with proportionate checks. Record anything not observed (native runs, captures, real accounts) in the PR as a limit; it is not a completion gate.
3. UI work follows the live FigCraft frames through shared components and the shared token vocabulary. Check a changed shared component against the component sheet once; check screens only for composition, layout and wiring. New tokens need a reusable distinction stated in the PR.
4. Route docs changes through the lead's merge-train lock. Do not push to main directly.

## Invariants that must survive every change

1. File edits and patches reject files changed since the authorized read. Mutations serialize through one synchronous mutex inside blocking store work; no mutex is held across `.await`.
2. File writes are atomic (temp file plus rename).
3. A tool call from an interrupted run, or from an attempt that already dispatched a tool, is never re-dispatched automatically.
4. Secrets never reach transcripts, logs, error text or headers.
5. File tools are unrestricted by default; the planned project-folder limit, when implemented, rejects escapes outside the selected root, including through symlinks.
6. Agent-supplied URLs and paths are sanitised and confirmed before they are opened.
7. Manual answers stay available; Away answers only while the user's Away switch is on; work starts only on explicit user acceptance; seats cannot write as another seat.

## 3. Remaining work

- **P2-15 · Review:** Hide `Store` and `StoreError` from the Runtime public API: make `Runtime::new`/`new_with_tools` crate-private, remove the `lib.rs` re-export and the public `From<StoreError>`. Callers already moved (#4672–#4801); #4802 removes the last App history fixture. Done: no crate outside `hull-runtime` names `hull_runtime::Store` or `StoreError`, CI green.
- **P4-01 · Cleanup:** Finish the shared token vocabulary: land #4804 (screen-specific theme values private to their screens, aliases removed; `theme.rs` 622→457 lines, 202→56 public items). Done: `theme.rs` exposes only shared type, spacing, control, treatment, palette and accessibility roles; no view defines a one-off size or colour that duplicates a shared token.

- **P4-02 · Cleanup:** Composer Dictate control is a circle: ready Dictate (`562640737708`, 28×28 R14) uses the shared circular control in `crates/app/src/voice_controls.rs:209–216` (now R6). Keep the mic, missing-model Settings path, hold-to-talk and opaque fallback. Done: idle Dictate is circular with the same keyboard and pointer actions; only recording is red.
- **P4-03 · Cleanup:** Composer dropdowns share one geometry: the Effort menu (`90194376617`, R14, 28 pt rows) and other composer menus use the shared menu shell and rows instead of the pinned toolkit `PopupMenu` defaults (`composer_pill/effort.rs:61–72`, 26 pt rows), keeping focus, checked state and route-scoped behavior. If the toolkit has no supported row/radius seam, move Effort onto the shared Hull menu shell used by the model menu. Done: Effort and model menus render with the same shell and row geometry.

- **P4-04 · Store:** Monthly routines: add a Monthly recurrence to `crates/core/src/workflows/routine.rs:29` and the Store scheduler (due advancement, catch-up once, DST rules from DECISIONS), matching FigCraft `90194314700`. Done: a monthly routine persists, fires on its day while Hull runs and catches up once on launch.
- **P4-05 · FigCraft:** Routine editor scheduling follows FigCraft (`90194313324` choices, `90194317765` date picker, `94489280513` short window): replace the Daily/Weekdays toggle in `routines_view/presentation/editor.rs:250–331` with shared frequency and date controls for one-off date, daily, weekdays, weekly and monthly (after P4-04). Done: each choice creates and edits a routine that runs; one-off dates are editable; the date picker stays reachable in a short window; the old toggle is deleted.

- **P4-06 · App:** Startup failure uses the shared durable error toast (`85899347185` / `85899347447`, message `562640732805` + Retry): replace the inline error column and 144 pt Retry in `crates/app/src/shell/render.rs:651–735` with the keyed toast lane, keep the existing retry handler and safe diagnostics (Details), retire the toast on recovery or restart. Done: one keyboard-accessible Retry, no duplicate presentation.

## Release checks still open

- Configured-provider journeys with an authorized account: Settings catalog save and reopen for OpenAI, Anthropic and an OpenAI-compatible route (older selected models stay visible), and image sends (Hull JPEG, seat-chat PNG and JPEG). Source and mounted coverage landed; the real-account runs are not yet observed.

## Owner decisions still open

| Question | Recommendation |
|---|---|
| Keep the full shortcut recorder and conflict editor for the first version? | Keep it; it ships and is covered. Revisit only with a concrete defect. |
| Which CLI subcommands stay (`seat send`, `transcript`, `inbox`)? | Keep the ones scripts or the rig call; fold the rest into `hull -p` flags after a grep. |
| After the first version, carry `user_profile` and `routines` across schema changes? | Yes, with a plain SQL copy of those two tables, not a migration framework. |
