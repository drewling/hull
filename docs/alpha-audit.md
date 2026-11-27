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
- **P5-02 · Cleanup:** Composer Dictate control is a circle: ready Dictate (`562640737708`, 28×28 R14) uses the shared circular control in `crates/app/src/voice_controls.rs:209–216` (now R6). Keep the mic, missing-model Settings path, hold-to-talk and opaque fallback. Done: idle Dictate is circular with the same keyboard and pointer actions; only recording is red.
- **P5-03 · Cleanup:** Composer dropdowns share one geometry: the Effort menu (`90194376617`, R14, 28 pt rows) and other composer menus use the shared menu shell and rows instead of the pinned toolkit `PopupMenu` defaults (`composer_pill/effort.rs:61–72`, 26 pt rows), keeping focus, checked state and route-scoped behavior. If the toolkit has no supported row/radius seam, move Effort onto the shared Hull menu shell used by the model menu. Done: Effort and model menus render with the same shell and row geometry.
- **P5-04 · Store:** Monthly routines: add a Monthly recurrence to `crates/core/src/workflows/routine.rs:29` and the Store scheduler (due advancement, catch-up once, DST rules from DECISIONS), matching FigCraft `90194314700`. Done: a monthly routine persists, fires on its day while Hull runs and catches up once on launch.
- **P5-05 · FigCraft:** Routine editor scheduling follows FigCraft (`90194313324` choices, `90194317765` date picker, `94489280513` short window): replace the Daily/Weekdays toggle in `routines_view/presentation/editor.rs:250–331` with shared frequency and date controls for one-off date, daily, weekdays, weekly and monthly (after P5-04). Done: each choice creates and edits a routine that runs; one-off dates are editable; the date picker stays reachable in a short window; the old toggle is deleted.
- **P5-06 · App:** Startup failure uses the shared durable error toast (`85899347185` / `85899347447`, message `562640732805` + Retry): replace the inline error column and 144 pt Retry in `crates/app/src/shell/render.rs:651–735` with the keyed toast lane, keep the existing retry handler and safe diagnostics (Details), retire the toast on recovery or restart. Done: one keyboard-accessible Retry, no duplicate presentation.
- **P5-07 · QA:** Configured-provider journeys with the existing authorized accounts (no new credentials): Settings catalog save and reopen for OpenAI, Anthropic and an OpenAI-compatible route with an older selected model still visible, and image sends (Hull JPEG, seat-chat PNG and JPEG). Fix any defect found. Done: each journey observed working on a current build, or the PR records which journey had no authorized account available.

- **P6 · page parity.** One item per live FigCraft page (`15 · References` holds specimens only). The owner compares the page with source on the current main, links an existing item for each gap or adds a new one here, and keeps one maintained status comment on the FigCraft page itself, labelled source-checked, rendered or interaction-observed, or open/unobserved, with frame refs. Shared components are checked once on `00`; screen pages check composition and flow. A page stays partial while any linked fix is unlanded; it is done when its fixes have landed, the affected composition has been rechecked, and every other frame matches landed source or is reference-only with a source or ruling basis.
  - **P6-00 · Cleanup:** Design system (`64424514014`): component sheet; each shared component checked once.
  - **P6-01 · Design:** Shell & navigation (`1`): sidebar and header source-checked.
  - **P6-01a · FigCraft:** Project home (`90194326061`): task-first layouts source-checked.
  - **P6-01b · Store:** Project lifecycle (`90194326062`): open.
  - **P6-01c · FigCraft:** Away & briefing (`90194326063`): partial and page-failure frames reference-only (7724706da single read).
  - **P6-02 · Design:** Chat & transcript (`68719480651`): Follow latest, terminal and delegation rows source-checked.
  - **P6-02a · Review:** File viewer (`128849023456`): samples source-checked; gutter and code-block inset are toolkit limits.
  - **P6-03 · Review:** Seat header & work plan (`77309427660`): loading wired; failure toast frame reference-only (inline Retry kept).
  - **P6-04 · Design:** Composer (`68719480652`): P5-02, P5-03.
  - **P6-05 · App:** Models & skill commands (`64424514012`): open.
  - **P6-06 · FigCraft:** Settings / Providers (`64424514013`): provider recovery source-checked; journeys are P5-07.
  - **P6-07 · Runtime:** Settings / Provider forms (`77309420719`): open.
  - **P6-09 · QA:** Settings / Learned (`68719480614`): open.
  - **P6-10 · QA:** Settings / Skills (`68719480617`): open.
  - **P6-10a · QA:** Settings / Tools (`85899356348`): open.
  - **P6-11 · Runtime:** Settings / MCP targets (`68719480618`): open.
  - **P6-12 · App:** Settings / Voice & shortcuts (`68719480619`): Voice install source-checked.
  - **P6-13 · FigCraft:** Inbox (`55834574999`): page-failure Retry and tabs source-checked.
  - **P6-13a · FigCraft:** Routines (`85899390739`): P5-04, P5-05.
  - **P6-14 · Design:** Onboarding (`55834574910`): Welcome source-checked; startup failure is P5-06.

Retired by ruling: the Hull chat project selector (thread `128849038356`).
