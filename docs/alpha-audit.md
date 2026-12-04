# Hull first version: remaining work

This is the one list of work left before Hull's first version. `GOAL.md` defines the product, `DECISIONS.md` holds binding calls, and the live FigCraft "Hull · Product design" document (`/Users/light/Documents/Hull-design/Hull · Product design.figcraft`) is the UI spec. Finished items, old measurements and the earlier audit prose live in Git history (last full version: `b49cbe83a:docs/alpha-audit.md`). The 24 November machinery list (families B and C) was reconciled on `b49cbe83a`: each entry is done or kept because it protects GOAL behavior or an invariant below.

## Rules

1. Each item names an owner, the concrete change and a done condition. Check current main before starting; keep PRs cohesive and delete what they replace, including tests that pin removed code.
2. Remove an item when its implementation lands on main with proportionate checks. Record anything not observed (native runs, captures) in the PR as a limit; it is not a completion gate. The team may use the user's real provider accounts at any time to verify.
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

- **Providers · Runtime, QA:** Code verified with fake servers (live lists, refusal latch, fallback); verify with the user's real accounts too (OpenAI/ChatGPT, Anthropic, OpenRouter, images); the team does it, no asking.
- **Shared controls · App, Cleanup:** Ghost pressed matched in light and dark; left: shared Button, native glass and accessible fallback parity.
- **Shared toast · QA:** Shared variants exist; left: unobstructed placement and wrapping without content jumps.
- **Shared lists · Store:** Scroll continuation and guarded Retry are implemented; left: confirm shared list parity in representative states.
- **Skill installation · Runtime, QA:** Preview and destination checks exist; left: prove the complete pinned path was presented before any write, or fail without writing.

### P6 page slices

Each unfinished page needs its main states compared in light and dark, plus its main compact state. Fix only visible differences of at least 2 pt or clearly noticeable colour or ink; smaller differences are accepted. Reuse existing captures and shared components.

- **00 Design system · Cleanup:** Outline/Small Button compared; left: other controls, glass and toast parity.
- **01 Shell · Design:** Expanded sidebar geometry compared; left: shared material, notices and other main states.
- **01a Project home · FigCraft:** Completed results and recovery partly compared; left: main states in both themes.
- **01b Lifecycle · Store:** Rename Retry updates the titlebar; left: check main states in both themes.
- **01c Away · FigCraft, Runtime:** Scroll continuation and recovery checked in scratch; left: main states in both themes.
- **02 Transcript · Store:** Tool width, large code card and after-Edit composer compared; left: other main states.
- **02a Viewer · Review:** Selected tree, Markdown, source, image, unsupported body, Loading and focused splitter compared; left: remaining states.
- **03 Work plan · Review:** Scroll and dark failure/dismissed states compared; left: other recovery states.
- **04 Composer · App:** Picker and warning removal landed; light attachment-error notice compared; left: main states in both themes.
- **05 Models and commands · App:** Ghost pressed matched in both themes; left: picker and command main states in both themes.
- **06 Providers · FigCraft:** Catalog, disconnected rows and save recovery partly compared; left: other main states.
- **07 Provider forms · Runtime:** OpenRouter form compared in both themes; left: other main states.
- **10 Skills · QA, FigCraft:** Library rows compared in both themes; left: other main states and the installation presentation invariant.
- **10a Tools and Appearance · QA:** Wide main geometry compared in both themes; left: remaining states.
- **13 Inbox · FigCraft:** Selection and guarded recovery partly compared; left: main states in both themes and shared notice placement.
- **13a Routines · Store:** Editor, calendar and continuation partly compared; left: main states in both themes and shared notice placement.
- **14 Onboarding · FigCraft:** Cards and Details partly compared; left: main states in both themes and shared dialog/notice placement.

### P6 page coverage

All 21 pages remain listed. Evidence and unobserved actions are recorded in the relevant PRs and capture artifacts.

| Page | FigCraft id | Owner | Status |
| --- | --- | --- | --- |
| 00 Design system | `64424514014` | Cleanup | partly compared: Outline/Small Button; other controls and material remain |
| 01 Shell & navigation | `1` | Design | partly compared: expanded sidebar geometry in both themes; material remains |
| 01a Project home | `90194326061` | FigCraft | partly compared: compact dark Active work surface, results and recovery |
| 01b Project lifecycle | `90194326062` | Store | partly compared: Rename save failure, both themes |
| 01c Away & briefing | `90194326063` | FigCraft | partly compared: light Waiting layout and scroll recovery |
| 02 Chat & transcript | `68719480651` | Store | partly compared: interrupted notice, tool width, large code card and after-Edit composer |
| 02a File viewer | `128849023456` | Review | partly compared: selected tree, Markdown, source, image, unsupported body, Loading and focused splitter, both themes |
| 03 Seat header & work plan | `77309427660` | Review | partly compared: scrolling in both themes and dark failure/dismissed states; recovery remains |
| 04 Composer | `68719480652` | App | partly compared: seat image attachment, Hull composer and light attachment-error notice; native glass remains |
| 05 Models & skill commands | `64424514012` | App | partly compared: skill token insertion and no-match anchor |
| 06 Settings / Providers | `64424514013` | FigCraft | partly compared: catalog, selection and disconnected rows |
| 07 Settings / Provider forms | `77309420719` | Runtime | partly compared: OpenRouter both themes, chooser light with accepted spacing residual |
| 09 Settings / Learned | `68719480614` | QA | visually compared: empty compact and paused profile, both themes; different evidence-list content and native actions unobserved |
| 10 Settings / Skills | `68719480617` | QA | partly compared: library rows, both themes, and conflict preview |
| 10a Settings / Tools and Appearance | `85899356348` | QA | partly compared: wide main geometry in both themes, selection and dark failure |
| 11 Settings / MCP targets | `68719480618` | Runtime | visually compared: empty and managed list, both themes |
| 12 Settings / Voice & shortcuts | `68719480619` | App | visually compared: Voice and shortcuts, both themes |
| 13 Inbox | `55834574999` | FigCraft | partly compared: answer input inset; shared notice obstruction remains |
| 13a Routines | `85899390739` | Store | partly compared: editor, calendar and continuation |
| 14 Onboarding | `55834574910` | FigCraft | difference recorded: shared dialog and notice placement |
| 15 References | `64424514015` | — | reference-only: learn-only material |
