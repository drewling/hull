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
6. Agent-supplied URLs and paths are sanitised and opened only on user action; browser links use HTTP(S), and default-app opening rejects executables.
7. Manual answers stay available; Away answers only while the user's Away switch is on; work starts only on explicit user acceptance; seats cannot write as another seat.

## 3. Remaining work

- **Providers · Runtime, QA:** Code verified with fake servers (live lists, refusal latch, fallback); real accounts: user checks his own connected build (OpenAI/ChatGPT, Anthropic, OpenRouter, images).
- **Shared controls · App, Cleanup:** Button and native glass controls have scoped comparisons; left: shared parity on a signed build, including Ghost pressed and accessible fallback.
- **Shared toast · QA:** Shared variants exist; left: unobstructed placement and wrapping without content jumps.
- **Shared dialog and forms · App:** Shared composition exists; left: land and compare shared title/close alignment in representative forms.
- **Shared lists · Store:** Scroll continuation and guarded Retry are implemented; left: confirm shared list parity in representative states.
- **Skill installation · Runtime, QA:** Preview and destination checks exist; left: prove the complete pinned path was presented before any write, or fail without writing.
- **Owner threads · Design, FigCraft:** Work Plan and MCP directions are applied; left: finish and close remaining user threads only after their changes land.

### P6 page slices

Each unfinished page needs its main states compared in light and dark, plus its main compact state. Fix only visible differences of at least 2 pt or clearly noticeable colour or ink; smaller differences are accepted. Reuse existing captures and shared components.

- **00 Design system · Cleanup:** Shared controls partly compared; left: signed Button, glass and toast parity.
- **01 Shell · Design:** Sidebar and switcher partly compared; left: main states in both themes and shared notices.
- **01a Project home · FigCraft:** Completed results and recovery partly compared; left: main states in both themes and safe links.
- **01b Lifecycle · Store:** Rename and Restore partly compared; left: land stale titlebar fix and check main states in both themes.
- **01c Away · FigCraft, Runtime:** Scroll continuation and recovery checked in scratch; left: main states in both themes.
- **02 Transcript · Store:** Tool rows and failed-image Edit partly compared; left: main states in both themes and open user threads.
- **02a Viewer · Review:** Shared grip and unsupported file partly compared; left: main states in both themes.
- **03 Work plan · Review:** Scroll continuation and partial-count removal landed; left: compare main states and recovery in both themes.
- **04 Composer · App:** Main controls partly compared; left: land user-requested picker and warning removal, then compare main states in both themes.
- **05 Models and commands · App:** Picker and command menu partly compared; left: main states in both themes and shared pressed behaviour.
- **06 Providers · FigCraft:** Catalog and save recovery partly compared; left: main states in both themes.
- **07 Provider forms · Runtime:** Forms and footer partly compared; left: shared dialog and main states in both themes.
- **09 Learned · QA:** Empty, populated and recovery states partly compared; left: main states in both themes.
- **10 Skills · QA, FigCraft:** Library and conflict preview partly compared; left: main states in both themes and the installation presentation invariant.
- **10a Tools and Appearance · QA:** Tools and selection partly compared; left: main states in both themes.
- **13 Inbox · FigCraft:** Selection and guarded recovery partly compared; left: main states in both themes and shared notice placement.
- **13a Routines · Store:** Editor, calendar and continuation partly compared; left: main states in both themes and shared notice placement.
- **14 Onboarding · FigCraft:** Cards and Details partly compared; left: main states in both themes and shared dialog/notice placement.

### P6 page coverage

All 21 pages remain listed. Evidence and unobserved actions are recorded in the relevant PRs and capture artifacts.

| Page | FigCraft id | Owner | Status |
| --- | --- | --- | --- |
| 00 Design system | `64424514014` | Cleanup | partly compared: shared controls and material remain |
| 01 Shell & navigation | `1` | Design | partly compared: sidebar, switcher and notices |
| 01a Project home | `90194326061` | FigCraft | partly compared: results and recovery |
| 01b Project lifecycle | `90194326062` | Store | difference recorded: Rename titlebar can stay stale |
| 01c Away & briefing | `90194326063` | FigCraft | partly compared: briefing and scroll recovery |
| 02 Chat & transcript | `68719480651` | Store | partly compared: tools, attachments and recovery |
| 02a File viewer | `128849023456` | Review | partly compared: grip and unsupported file |
| 03 Seat header & work plan | `77309427660` | Review | partly compared: scrolling and failure recovery |
| 04 Composer | `68719480652` | App | difference recorded: user-directed warning removal pending |
| 05 Models & skill commands | `64424514012` | App | partly compared: picker and command menu |
| 06 Settings / Providers | `64424514013` | FigCraft | partly compared: catalog and selection |
| 07 Settings / Provider forms | `77309420719` | Runtime | difference recorded: shared dialog alignment |
| 09 Settings / Learned | `68719480614` | QA | partly compared: profile and recovery |
| 10 Settings / Skills | `68719480617` | QA | partly compared: library and conflict preview |
| 10a Settings / Tools and Appearance | `85899356348` | QA | partly compared: Tools and Appearance selection |
| 11 Settings / MCP targets | `68719480618` | Runtime | visually compared: empty and managed list, both themes |
| 12 Settings / Voice & shortcuts | `68719480619` | App | visually compared: Voice and shortcuts, both themes |
| 13 Inbox | `55834574999` | FigCraft | difference recorded: shared notice obstruction |
| 13a Routines | `85899390739` | Store | partly compared: editor, calendar and continuation |
| 14 Onboarding | `55834574910` | FigCraft | difference recorded: shared dialog and notice placement |
| 15 References | `64424514015` | — | reference-only: learn-only material |
