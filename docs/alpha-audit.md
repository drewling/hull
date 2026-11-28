# Hull first version: remaining work

This is the one list of work left before Hull's first version. `GOAL.md` defines the product, `DECISIONS.md` holds binding calls, and the live FigCraft "Hull · Product design" document (`/Users/light/Documents/Hull-design/Hull · Product design.figcraft`) is the UI spec. Finished items, old measurements and the earlier audit prose live in Git history (last full version: `b49cbe83a:docs/alpha-audit.md`). The 24 November machinery list (families B and C) was reconciled on `b49cbe83a`: each entry is done or kept because it protects GOAL behavior or an invariant below.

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

- **P7-01 · Runtime + App:** Provider model catalogs are complete (user-observed: Claude shows about five models, OpenAI shows none, OpenRouter must list its whole catalog). Discovery returns each route's full available catalog, following pagination where the API requires it; OpenAI never appears empty because of a discovery, auth, parse or filter failure; Claude reflects the actual API response, not a fixed shortlist; OpenRouter and OpenAI-compatible routes list everything they return. Curated defaults stay a small starting selection, separate from catalog membership. In the existing model picker users search, select a subset, save and reopen it; saved IDs stay visible across discovery failures and catalog changes. Loading, empty, error and auth or endpoint incompatibility are distinct, with the existing Retry pattern; any capability limit is stated, never silent truncation. Delete the static or duplicate catalog paths this replaces. Done: tests with full, paginated, empty and failing responses plus saved selections pass on main; live account runs belong to P5-07.
- **P7-02 · Cleanup:** Keyboard focus follows control shape everywhere (user-observed: square rings around the rounded composer Model and Effort pickers, and the two pickers look different although they are the same kind of control). Model and Effort use the same shared trigger, menu shell and rows; accidental shape, padding, type and state differences go, intentional content and selection behavior stays. The shared focus treatment follows rounded, pill and circle geometry without clipping, so every caller benefits; the bespoke paths are deleted. Done: both pickers captured with real keyboard focus in light and dark on a signed scratch build, and the other control families in the reuse sweep checked for the same mismatch.
- **P5-07 · QA:** Configured-provider journeys with the existing authorized accounts (no new credentials): Settings catalog save and reopen for OpenAI, Anthropic and an OpenAI-compatible route with an older selected model still visible, and image sends (Hull JPEG, seat-chat PNG and JPEG). Fix any defect found. Done: each journey observed working on a current build, or the PR records which journey had no authorized account available.

- **P6 · page parity.** One item per live FigCraft page (`15 · References` holds specimens only). The owner compares the page with source on the current main, links an existing item for each gap or adds a new one here, and keeps one maintained status comment on the FigCraft page itself. Every page or component review ends with a short plain-language finding (what matches, what still differs, and whether it was checked in code or seen in the running app) sent to `dev-figcraft`, which updates that existing comment in place; the review stays open until FigCraft confirms the save. This never gates publication, CI or merge. The comment is labelled source-checked, rendered or interaction-observed, or open/unobserved, with frame refs. Shared components are checked once on `00`; screen pages check composition and flow. A page stays partial while any linked fix is unlanded; it is done when its fixes have landed, the affected composition has been rechecked, and every other frame matches landed source or is reference-only with a source or ruling basis.
  - **P6-00 · Cleanup:** Design system (`64424514014`).
  - **P6-01 · Design:** Shell & navigation (`1`).
  - **P6-01a · FigCraft:** Project home (`90194326061`).
  - **P6-01c · FigCraft:** Away & briefing (`90194326063`).
  - **P6-02 · Store:** Chat & transcript (`68719480651`).
  - **P6-02a · Runtime:** File viewer (`128849023456`): its edge (and the file tree's) uses the main sidebar's divider and hover handle; the bespoke `file_divider` goes.
  - **P6-04 · App:** Composer (`68719480652`).
  - **P6-05 · App:** Models & skill commands (`64424514012`).
  - **P6-06 · FigCraft:** Settings / Providers (`64424514013`).
  - **P6-07 · Runtime:** Settings / Provider forms (`77309420719`).
  - **P6-11 · Runtime:** Settings / MCP targets (`68719480618`).
  - **P6-12 · App:** Settings / Voice & shortcuts (`68719480619`).
  - **P6-13 · FigCraft:** Inbox (`55834574999`).
  - **P6-13a · FigCraft:** Routines (`85899390739`).
  - **P6-14 · FigCraft:** Onboarding (`55834574910`).

Retired by ruling: the Hull chat project selector (thread `128849038356`).
