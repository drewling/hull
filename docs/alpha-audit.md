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

- **P5-07 · QA:** Configured-provider journeys with the existing authorized accounts (no new credentials): Settings catalog save and reopen for OpenAI, Anthropic and an OpenAI-compatible route with an older selected model still visible, and image sends (Hull JPEG, seat-chat PNG and JPEG). Fix any defect found. Done: each journey observed working on a current build, or the PR records which journey had no authorized account available.

- **P6 · page coverage.** Every page of the live FigCraft "Hull · Product design" document stays listed here with its comparison status; rows are never removed. Status words: *visually compared* (every product state on the page seen in a signed scratch build), *partly compared* (the named states seen, the rest still needed), *differences being fixed* (linked item), *needs visual comparison*, *difference recorded* (a known mismatch that is neither fixed nor accepted by the user), *reference-only* (no product UI). Code-checked is not visually compared. The page owner keeps one plain-language status comment on the FigCraft page; reviews end with a finding sent to `dev-figcraft`, which updates that comment.

| Page | FigCraft id | Owner | Status |
| --- | --- | --- | --- |
| 00 Design system | `64424514014` | Cleanup | partly compared: Select hover border and focus under pointer, Appearance menu (`b46243994`); needs: Select pressed state, menu icon slot after #4935, disabled Primary after #4936 |
| 01 Shell & navigation | `1` | Design | partly compared: sidebar, switcher 259 pt (`3f4ce8f60`), durable backup notice centred, persistent, keyboard Dismiss (`aa3976289`), durable and transient notices coexisting without overlapping each other at 1280×480 (`6b571acbe`), two durable notices as separate cards, each Dismiss reached by Tab (`f60519934`), shelf scroll at cap with three durable notices at 760×480, body wheel leaving the shelf in place (`18a8c98d5`); needs: shelf in the content column beside the sidebar after #4999 |
| 01a Project home | `90194326061` | FigCraft | partly compared: loaded page, muted team-file notice (`3f4ce8f60`), loading skeletons for Active work and Completed results (`6b571acbe`), "Project folder not found" with Try again (`2ec46d443`); Try again not activated |
| 01b Project lifecycle | `90194326062` | Store | partly compared: rename default/empty, footer, height (`043734959`), disabled Save neutral with outline (`eaf4080c0`), rename save failure with inline Retry (`9265da7bf`), preserved-screen notice with filename and Dismiss (`f60519934`), Archive and Restore from the project menu, with seats and Inbox badge returned and Project Home reopened (`18a8c98d5`); needs: "Archived" status in header and sidebar row (Design ruling), delete (no project Delete found in source or frame; to reconcile) |
| 01c Away & briefing | `90194326063` | FigCraft | visually compared: loaded briefing, Done/Open (`51f8babc2`), failure with Retry (`eea6b1083`); Retry activation unobserved |
| 02 Chat & transcript | `68719480651` | Store | partly compared: interrupted notice (`3bd6d11ad`), composer at rest, pre-send "Couldn't check providers." with Try again and Send disabled (`f60519934`); needs: transcript states |
| 02a File viewer | `128849023456` | Review | partly compared: outer divider hover (`021e9937d`), source gutter 43 pt and code fences (`183a93bb4`), fence label left (`043734959`); needs: inner tree handle, drag |
| 03 Seat header & work plan | `77309427660` | Review | partly compared: open plan Working/Done/Next (`3bd6d11ad`), 760×800 narrow open plan with long step wrap (`9265da7bf`); needs: 760×480 long-plan wheel scroll after #4997; Loading is a real transient with no deterministic scratch hold |
| 04 Composer | `68719480652` | App | partly compared: Model/Effort focus closed and open (`ef10beb84`, `7ffbacc25`), Schedule toggle off/on/focused (`043734959`), ready unsent Hull draft with circular Attach at rest, Medium label and opaque enabled Send in both themes (`6b571acbe`); Send not activated, Attach focus ring by Tab (`2ec46d443`); needs: Attach tooltip (present in source, not captured) |
| 05 Models & skill commands | `64424514012` | App | partly compared: palette ring (`f28fb72c2`), failed lookup with Retry and saved model (`b90889eed`), ready draft with selected model (`9265da7bf`), Sign in with ChatGPT unsupported state in the picker (`eaf4080c0`); needs: Skill menu |
| 06 Settings / Providers | `64424514013` | FigCraft | partly compared: saved route (`deb284129`), catalog search filtering, catalog 500 failure with Retry (`6b571acbe`); needs: Sign in with ChatGPT unsupported state in Settings, live provider accounts (P5-07) |
| 07 Settings / Provider forms | `77309420719` | Runtime | partly compared: add failure toast (source), provider focus tests; needs: add-route preview with full catalog |
| 09 Settings / Learned | `68719480614` | QA | partly compared: empty and populated, Reset (`d8ec2923d`), Forget and Reset profile focus rings by Tab (`f60519934`); Reset and Forget not activated |
| 10 Settings / Skills | `68719480617` | QA | partly compared: library, dark switch, Discover (`183a93bb4`), Repositories dialog with footer (`aa3976289`), partial scan with available skill kept and Retry, Repositories footer divider and right-aligned actions (`2ec46d443`); Retry not activated |
| 10a Settings / Tools and Appearance | `85899356348` | QA | partly compared: Tools (`06c88fa08`), Appearance select focus (`d8ec2923d`), outlined trigger and 14 pt-radius menu (`043734959`); needs: menu icon slot and label inset after #4935 |
| 11 Settings / MCP targets | `68719480618` | Runtime | partly compared: populated Registered and Skipped rows, name ink at y176 and y234 with 58 pt pitch matching the frame (`806b8dcb6`); Unknown is a retained fallback; no reachable published Unknown path identified (Design ruling), unobserved |
| 12 Settings / Voice & shortcuts | `68719480619` | App | partly compared: Voice card, key chips (`d8ec2923d`), malformed keymap error notice, row and chip focus (`f60519934`); needs: focused chip revealed at 760×480 after #4994 |
| 13 Inbox | `55834574999` | FigCraft | differences being fixed: P7-04c (#4906 word joiner does not stop the wrap; signed `806b8dcb6` still shows a lone "?"; GPUI wrapper fix in progress) |
| 13a Routines | `85899390739` | Store | partly compared: editor and Seat dropdown (`d8ec2923d`), red menu Delete (`b46243994`), Delete confirmation footer (`2ec46d443`), save failure "Couldn't save routine." with Retry and draft kept (`2ec46d443`); needs: Seat/Schedule 200 pt menus after #4981 |
| 14 Onboarding | `55834574910` | FigCraft | partly compared: first-run cards at rest (`51f8babc2`), card focus rings (`f60519934`), card hover and 760×480 side-by-side cards (`18a8c98d5`), startup failure "Couldn't start agents." with Retry and Details (`f60519934`); Retry not activated |
| 15 References | `64424514015` | — | reference-only (learn-only references) |

- **P7-04 · fix the recorded differences** (fix is the default; a toolkit limit or team ruling is not user acceptance). Use existing seams first; where the toolkit lacks one, make one small pinned and reviewed `gpui-component` patch for all toolkit items together, not copied controls or per-screen overlays. A page row moves off *difference recorded* only after fix and recheck.
  - **P7-04c · Cleanup:** Inbox titles never leave trailing punctuation alone on a line (13).

Retired by ruling: the Hull chat project selector (thread `128849038356`).
