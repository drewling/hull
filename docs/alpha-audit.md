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
| 00 Design system | `64424514014` | Cleanup | partly compared: Select hover border and focus under pointer (`b46243994`), disabled Primary neutral with outline (`2ec46d443`), configured menus at 28 pt rows, no gap, 4 pt inset for Appearance and Project Actions, Effort 160 pt wide with 32 pt pitch (`fe490ba00`); Select pressed unobserved (offscreen press is atomic; no direct Select caller) |
| 01 Shell & navigation | `1` | Design | visually compared: sidebar, switcher 259 pt (`3f4ce8f60`), durable backup notice centred, persistent, keyboard Dismiss (`aa3976289`), durable and transient notices coexisting without overlapping each other at 1280×480 (`6b571acbe`), two durable notices as separate cards, each Dismiss reached by Tab (`f60519934`), shelf scroll at cap with three durable notices at 760×480, body wheel leaving the shelf in place (`18a8c98d5`), two durable notices in the content column with the sidebar under the titlebar (`fe490ba00`); wheel after the content-column move and earliest animation unobserved |
| 01a Project home | `90194326061` | FigCraft | partly compared: loaded page, muted team-file notice (`3f4ce8f60`), loading skeletons for Active work and Completed results (`6b571acbe`), "Project folder not found" with Try again (`2ec46d443`), Try again recovering a restored folder (`40cd8c178`), wheel scroll at 760×480 revealing missions and Inbox over rows and margin (`a0a510d9d`) |
| 01b Project lifecycle | `90194326062` | Store | partly compared: rename default/empty, footer, height (`043734959`), disabled Save neutral with outline (`eaf4080c0`), rename save failure with inline Retry (`9265da7bf`), preserved-screen notice with filename and Dismiss (`f60519934`), Archive and Restore from the project menu, with seats and Inbox badge returned and Project Home reopened (`18a8c98d5`); "Archived" in header and sidebar row, cleared on Restore (`b0fba847c`); no project Delete in first-version scope (Design ruling) |
| 01c Away & briefing | `90194326063` | FigCraft | partly compared: loaded briefing, Done/Open (`51f8babc2`), failure with Retry (`eea6b1083`), Retry loading the briefing (`fe490ba00`), empty, held Loading, forced Partial with Retry and long Waiting list scroll (`2a0d7339f`); paging frames reference-only; many Updates and pagination activation unobserved |
| 02 Chat & transcript | `68719480651` | Store | partly compared: interrupted notice (`3bd6d11ad`), composer at rest, pre-send "Couldn't check providers." with Try again and Send disabled (`f60519934`), tool rows collapsed and expanded, code cards, HTTP 402 failed turn with Edit (`128763127`), user Stop ending Stopped with no provider error (`fe490ba00`), code in theme mono with focus border (`9881ddbd3`), numbered syntax-coloured code with wheel and End reaching long-line tails (`a0a510d9d`), large-block plain fallback with notice beside the language (`0b4138500`), focused message Copy revealed (`d9adaceb3`); needs: rejected image Edit and draft (mounted test only), code-card Copy reveal after #5039 |
| 02a File viewer | `128849023456` | Review | partly compared: source gutter 43 pt and code fences (`183a93bb4`), fence label left (`043734959`), inner, outer and sidebar dividers as full-length accent hairline on hover (`c57e5718e`); drag tested in a mounted test only |
| 03 Seat header & work plan | `77309427660` | Review | partly compared: open plan Working/Done/Next (`3bd6d11ad`), 760×800 narrow open plan with long step wrap (`9265da7bf`); long plan wheel scroll to Load more at 760×480 (`c57e5718e`); Load more revealed by Tab after click-open with full focus outline (`4a7d42eea`); Loading is a real transient with no deterministic scratch hold |
| 04 Composer | `68719480652` | App | partly compared: Model/Effort focus closed and open (`ef10beb84`, `7ffbacc25`), Schedule toggle off/on/focused (`043734959`), ready unsent Hull draft with circular Attach at rest, Medium label and opaque enabled Send in both themes (`6b571acbe`); Send not activated, Attach focus ring by Tab (`2ec46d443`); Attach tooltip "Files up to 5 MiB." (`40cd8c178`) |
| 05 Models & skill commands | `64424514012` | App | partly compared: palette ring (`f28fb72c2`), failed lookup with Retry and saved model (`b90889eed`), ready draft with selected model (`9265da7bf`), Sign in with ChatGPT unsupported state in the picker (`eaf4080c0`), skill menu selection and scroll with shared selected fill (`fe490ba00`); "Model unavailable" for a signed-out default with another usable route (`40cd8c178`) |
| 06 Settings / Providers | `64424514013` | FigCraft | partly compared: saved route (`deb284129`), catalog search filtering, catalog 500 failure with Retry (`6b571acbe`); needs: Sign in with ChatGPT unsupported state in Settings, live provider accounts (P5-07) |
| 07 Settings / Provider forms | `77309420719` | Runtime | partly compared: 504 pt form, pinned footer, Add disabled until a model is chosen, left-aligned rows with trailing check, keyless route saved and listed in the picker (`b0fba847c`, `fe490ba00`); compact shared Back left-aligned above the title on the OpenRouter entry (`1bb7b1bc5`), Save and overflowing model list revealed by Tab with full focus ring (`5a790ed64`, `c72d5d4b0`) |
| 09 Settings / Learned | `68719480614` | QA | partly compared: empty and populated, Reset (`d8ec2923d`), Forget and Reset profile focus rings by Tab (`f60519934`), initial load error with Retry, Forget rejected with the profile kept, held Forget showing Updating profile (`0b4138500`), Forget and Reset revealed by Tab at 760×480 (`5a790ed64`); stale-profile refresh unobserved |
| 10 Settings / Skills | `68719480617` | QA | partly compared: library, dark switch, Discover (`183a93bb4`), Repositories dialog with footer (`aa3976289`), partial scan with available skill kept and Retry, Repositories footer divider and right-aligned actions (`2ec46d443`), Retry restoring the skill and clearing the notice (`fe490ba00`), project skill shadowing a user skill (`b0fba847c`); compact Tab reveal of rows, Manage skill folders and install switch (`0b4138500`), Skill folders with nine sources and pinned Done (`c72d5d4b0`); install preview unobserved (no loopback fixture); needs: Add folder revealed on Tab wrap (#5041) |
| 10a Settings / Tools and Appearance | `85899356348` | QA | visually compared: Tools (`06c88fa08`), Appearance select focus (`d8ec2923d`), outlined trigger and 14 pt-radius menu (`043734959`); Appearance menu 28 pt rows with leading check (`fe490ba00`); selection activation and held press unobserved |
| 11 Settings / MCP targets | `68719480618` | Runtime | partly compared: populated Registered and Skipped rows, name ink at y176 and y234 with 58 pt pitch matching the frame (`806b8dcb6`), empty `.mcp.json` guidance at 760×480 (`2a0d7339f`); Unknown is a retained fallback; no reachable published Unknown path identified (Design ruling), unobserved |
| 12 Settings / Voice & shortcuts | `68719480619` | App | partly compared: Voice card, key chips (`d8ec2923d`), malformed keymap error notice, row and chip focus (`f60519934`), focused chips scrolled into view by Tab at 760×480 (`128763127`), rebinding, conflict message and Reset (`a0a510d9d`), Voice credit copy after #5007 (`a0a510d9d`); Voice download and install states unobserved |
| 13 Inbox | `55834574999` | FigCraft | partly compared: long question title wraps with "?" kept on the last word in both themes after #4992 (`128763127`); live frame uses a different fixture and height, text box unmeasured; Answered empty (`a0a510d9d`), "Couldn't load the Inbox." with Retry (`68aa01560`), answer and defer flow (`2a0d7339f`), Your answer revealed by Tab (`d9adaceb3`); needs: requester link revealed on Tab wrap after #5036 |
| 13a Routines | `85899390739` | Store | partly compared: editor and Seat dropdown (`d8ec2923d`), red menu Delete (`b46243994`), Delete confirmation footer (`2ec46d443`), save failure "Couldn't save routine." with Retry and draft kept (`2ec46d443`), Seat and Schedule menus 200 pt with trailing checks (`fe490ba00`), create, edit, pause, resume and delete (`9881ddbd3`); list reloads after each change and after save Retry (`2a0d7339f`); schedule controls revealed by Tab with the date field named Date (`f5a0e87d8`, `3c95ac7b9`) |
| 14 Onboarding | `55834574910` | FigCraft | visually compared: first-run cards at rest (`51f8babc2`), card focus rings (`f60519934`), card hover and 760×480 side-by-side cards (`18a8c98d5`), startup failure "Couldn't start agents." with Retry and Details (`f60519934`); Retry and Details activation unobserved |
| 15 References | `64424514015` | — | reference-only (learn-only references) |

- **P8 · finish unfinished page behavior** found in partly-compared rows. Each item is a source change with an owner; it closes when the change lands with proportionate checks.
  - **P8-01 · Runtime:** Voice model download, progress, installed and cancel states match page 12 (12).
  - **P8-02 · Flow audit:** Learned refresh and rebuild failures say what actually happened, with truthful recovery (09).
  - **P8-03 · Review:** File viewer opens, resizes and moves focus with the shared motion and focus system (02a).
  - **P8-04 · Store:** Away briefing handles many Updates and long lists per page 01c (01c).
  - **P8-05 · App:** the Settings default model picker shows a trailing check on the saved model (06).
  - **P8-06 · Cleanup:** shared components match the page 00 component sheet (00).
  - **P8-07 · Design:** Composer and skill command states on pages 04 and 05 render as designed (04, 05).
  - **P8-08 · Cleanup:** the Skills Discover install destination menu uses the shared configured menu with a trailing check on the current source and reveals it (10).
  - **P8-09 · FigCraft:** Skills install preview source matches the live frame without installing or calling the network (10).
  - **P8-10 · Visual audit:** Project home and lifecycle frames match source composition (01a, 01b).
  - **P8-11 · QA:** Seat header and work plan frames match source composition (03).
  - **P8-12 · Store:** transcript states on page 02 match source (02).
  - **P8-13 · Flow audit:** Inbox detail explains what Answer and Retry send, shows typed review links and keeps rows while loading (13).
  - **P8-14 · Visual audit:** Provider forms match the current Find models flow and compatible entry copy (07).
  - **P8-15 · Flow audit:** dictation distinguishes denied permission from a missing input device (12).
  - **P8-16 · App, QA:** Skill detail shows enabled, status and source separately; Tools load failure offers Retry (10, 10a).
  - **P8-17 · Cleanup:** the titlebar switcher keeps its name at 960 pt and wider with the sidebar collapsed (01).
  - **P8-18 · Store:** Routines disables New routine while seat eligibility is unresolved or the roster is empty, shows the add-a-seat hint only for a confirmed empty roster, and validates the time inline (13a).
  - **P8-19 · Visual audit:** disconnected Anthropic shows Connect with the Claude Code login on its own line (06).
  - **P8-20 · Visual audit:** File viewer read and decode failures share one centered error with Retry (02a).
  - **P8-21 · Runtime:** File viewer source files are syntax-coloured within the shared size bound (02a).
  - **P8-22 · Visual audit:** Away briefing Loading uses the same spacing with or without a known interval (01c).
  - **P8-23 · App:** every toast shows in one top-centred host (no bottom lane, no duplicate of the same notice), auto-dismisses 8 seconds after it is first shown without resolving its underlying state, keeps one fixed height for one or two lines with equal action insets, and an unresolved state keeps one Retry in page content after its toast expires.
  - P8-24 to P8-30 share these done conditions: each family owns its normal, hover, pressed, disabled, focus, loading and selected states in one place; callers keep only intentional variants; legacy caller overrides and old builders are deleted. A new helper while old builders remain is not done.
  - **P8-24 · Cleanup:** every action button uses one shared button primitive with explicit variants; old less-rounded button builders and bespoke button styles are deleted.
  - **P8-25 · Visual audit:** inputs, selects, text areas and search fields use one shared core each; duplicate styles are deleted.
  - **P8-26 · Store:** menus, selects, popovers and dialog containers share one geometry: anchor, clamp to the available viewport, pinned header and footer, list-only scroll, focused-row reveal and one Escape and outside-click policy (destructive dialogs and manual answers keep their existing dismissal rules); duplicate styles and per-menu bounds are deleted. P8-25 and P8-28 use the same core.
  - **P8-27 · QA:** toggles, switches and checkboxes use one shared core; duplicate styles are deleted.
  - **P8-28 · Runtime:** dialogs and their footers use the shared dialog builder and DialogFooter; duplicate layouts are deleted.
  - **P8-29 · App:** cards, rows and notices use shared treatments; duplicate styles are deleted.
  - **P8-30 · Flow audit:** tooltips and focus rings use the shared tooltip and focus ring; duplicates are deleted.

Retired by ruling: the Hull chat project selector (thread `128849038356`).
