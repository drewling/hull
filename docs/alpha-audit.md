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
- **P7-03 · Design:** The data-backup notice uses the shared durable toast (user-observed: the old full-width "Previous Hull data is preserved … hull.sqlite.vNN.bak" strip with Dismiss). Replace the bespoke strip (`shell/widgets.rs` data_reset_strip and its two render paths) with one centred durable notice that keeps the truthful backup message and an explicit Dismiss with a keyboard path; it never auto-hides. Delete the strip, its extra render paths and tests that only pin its layout. Done: the shared notice is captured on a signed scratch build with a synthetic backup state; exceptional and recovery notices are part of the control-family review.
- **P5-07 · QA:** Configured-provider journeys with the existing authorized accounts (no new credentials): Settings catalog save and reopen for OpenAI, Anthropic and an OpenAI-compatible route with an older selected model still visible, and image sends (Hull JPEG, seat-chat PNG and JPEG). Fix any defect found. Done: each journey observed working on a current build, or the PR records which journey had no authorized account available.

- **P6 · page coverage.** Every page of the live FigCraft "Hull · Product design" document stays listed here with its comparison status; rows are never removed. Status words: *visually compared* (every product state on the page seen in a signed scratch build), *partly compared* (the named states seen, the rest still needed), *differences being fixed* (linked item), *needs visual comparison*, *difference recorded* (a known mismatch that is neither fixed nor accepted by the user), *reference-only* (no product UI). Code-checked is not visually compared. The page owner keeps one plain-language status comment on the FigCraft page; reviews end with a finding sent to `dev-figcraft`, which updates that comment.

| Page | FigCraft id | Owner | Status |
| --- | --- | --- | --- |
| 00 Design system | `64424514014` | Cleanup | difference recorded: Select hover/pressed border (toolkit) |
| 01 Shell & navigation | `1` | Design | differences being fixed: P7-03 |
| 01a Project home | `90194326061` | FigCraft | partly compared: loaded page, muted team-file notice (`3f4ce8f60`), Message lead (`f28fb72c2`); needs: loading state, folder-loss recovery |
| 01b Project lifecycle | `90194326062` | Store | differences being fixed: rename footer (divider, outlined Cancel, wide pill Save) by Store; rename default and empty seen (`eea6b1083`); needs: save failure, preserved recovery, delete |
| 01c Away & briefing | `90194326063` | FigCraft | visually compared: loaded briefing, Done/Open (`51f8babc2`), failure with Retry (`eea6b1083`); Retry activation unobserved |
| 02 Chat & transcript | `68719480651` | Store | partly compared: interrupted notice (`3bd6d11ad`), composer at rest; needs: provider-check failure with Retry, transcript states |
| 02a File viewer | `128849023456` | Review | difference recorded: editor gutter and code-block inset (toolkit) |
| 03 Seat header & work plan | `77309427660` | Review | partly compared: open plan Working/Done/Next (`3bd6d11ad`); needs: Loading, narrow view |
| 04 Composer | `68719480652` | App | differences being fixed: P7-02 |
| 05 Models & skill commands | `64424514012` | App | differences being fixed: P7-01, P7-02 |
| 06 Settings / Providers | `64424514013` | FigCraft | differences being fixed: P7-01 |
| 07 Settings / Provider forms | `77309420719` | Runtime | differences being fixed: P7-01 |
| 09 Settings / Learned | `68719480614` | QA | partly compared: empty and populated, Reset (`d8ec2923d`); needs: Reset/Forget keyboard focus |
| 10 Settings / Skills | `68719480617` | QA | partly compared: library, dark switch (`51079f1ff`); needs: Discover/Manage after pill fix, loading, partial-scan Retry |
| 10a Settings / Tools and Appearance | `85899356348` | QA | differences being fixed: P7-04a (Appearance menu 105×88 vs 160×108, filled vs outlined trigger); Tools seen (`06c88fa08`) |
| 11 Settings / MCP targets | `68719480618` | Runtime | difference recorded: rows 2 pt low, 2 pt taller pitch |
| 12 Settings / Voice & shortcuts | `68719480619` | App | partly compared: Voice card, key chips (`d8ec2923d`); needs: Shortcuts error notice, row focus |
| 13 Inbox | `55834574999` | FigCraft | difference recorded: lone trailing "?" wraps to its own line |
| 13a Routines | `85899390739` | Store | difference recorded: menu Delete is neutral, not red (toolkit) |
| 14 Onboarding | `55834574910` | FigCraft | partly compared: first-run cards at rest (`51f8babc2`); needs: card hover/focus, startup failure with Retry |
| 15 References | `64424514015` | — | reference-only (learn-only references) |

- **P7-04 · fix the recorded differences** (fix is the default; a toolkit limit or team ruling is not user acceptance). Use existing seams first; where the toolkit lacks one, make one small pinned and reviewed `gpui-component` patch for all toolkit items together, not copied controls or per-screen overlays. A page row moves off *difference recorded* only after fix and recheck.
  - **P7-04a · Cleanup (toolkit patch):** Select hover/pressed border (00), Appearance menu size and outlined trigger (10a), named destructive menu item so Routines Delete is red and keeps its accessible name (13a), editor gutter and code-block inset (02a).
  - **P7-04b · Runtime:** MCP rows match the frame's first-row position and pitch (11).
  - **P7-04c · FigCraft:** Inbox titles never leave trailing punctuation alone on a line (13).

Retired by ruling: the Hull chat project selector (thread `128849038356`).
