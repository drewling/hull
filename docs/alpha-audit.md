# Hull alpha: remaining work

The ordered list of what is left before alpha. `GOAL.md` defines the product, `DECISIONS.md` holds decisions, and the live FigCraft file "Hull · Product design" is the UI spec. This list was rebuilt from a full triage on 2026-12-04; older versions are in Git history.

## Rules

1. Each task names the change and a done condition. Check current main first; delete what the change replaces, including tests that pin removed code.
2. Remove a task from this file in the PR that lands it. Note anything you did not observe in the PR; it never blocks landing. The owner's real accounts are available for verification at any time.
3. UI follows live FigCraft through shared components and `theme.rs` tokens. Where the app and FigCraft disagree, FigCraft wins unless the task says otherwise.
4. Every simplification task should land net-negative in production lines. The invariants every change must keep are in `docs/RUST.md`.

## How to run this

Five workstreams. A, B and C touch different files and can run at the same time in separate sessions. D starts after A (they share the model code). E is last. Within a workstream, do tasks in order: each is one PR.

| Workstream | Area | Runs |
|---|---|---|
| A. Provider sign-in and models | `crates/providers`, runtime provider code, model picker | now |
| B. Glass and shared surfaces | `crates/app` components, composer, `vendor/gpui-component` | now |
| C. FigCraft file cleanup | FigCraft only, no code | now |
| D. Architecture simplification | runtime, store, app data layer | after A |
| E. Match the app to FigCraft | whole app, FigCraft | after B and C |

To work in FigCraft, join the live file as a guest with `figcraft-cli mcp` and `collab.join` using the link in `~/.openrig/private/figcraft-join.txt` (the owner refreshes it when the host restarts). The saved file is `~/Documents/Hull-design/Hull · Product design.figcraft`. The file lints are `~/.openrig/watchdogs/figcraft-structure-lint.py` and `figcraft-layout-lint.py`; both run on the saved file.

## A. Provider sign-in and models

Done: sign-in, model catalog and model menu landed (see Git history). Model code in the app is still large because it is keyboard, focus and accessibility plumbing that `AGENTS.md` requires; shrink it only with the shared-component work in B and D.

A4 (open): app model code is 2,355 lines (`model_picker.rs` 413, `choices.rs` 146, `menu.rs` 188, `discovery.rs` 142, `model_catalog.rs` 40, `composer_pill/model_menu.rs` 554, `model_chip.rs` 529, `settings_view/providers/model_page.rs` 343), against a target under 700. The settings model page, the picker's discovery and catalog types and the menu rows are already minimal; what remains is: the chip's focus-restore and keyboard wrapper, inactive and status chip variants (`model_chip.rs`), the picker's save retry, pending/failed state and send blockers that `seat_view/provider_recovery.rs`, `welcome.rs` and `send.rs` read, and a hand-rolled searchable menu (the vendored `Select` has no search). Reaching the target needs one searchable popover in `components.rs` shared by the model menu, the effort menu and the default-model select, plus moving the send and recovery checks off the picker (D).

## B. Glass and shared surfaces

Why: FigCraft specifies one glass system: one native underlay (`control_glass.rs`, `NSGlassEffectView`) and a separate desktop blur for the sidebar. The owner has ruled out fallbacks in alpha: no opaque fallback surface; the system material handles the accessibility settings itself. The app has the one mechanism, but glass is an opt-in flag at each call site with three different hand-rolled opaque fallbacks, so some controls are glass that FigCraft draws solid.

The FigCraft masters that own a glass layer are the source of truth. On 2026-12-04 they were: `Control / Button` tones Default, Primary and Destructive (tone Quiet is solid); `Control / Segmented choice` selected segment; `Composer / Model selector`; `Composer / Effort selector`; `Composer / Run or schedule`; `Menu / Popover`; `Command palette`; `Inbox / Selected pill`; `Transcript / Follow latest`. Menus, the Select popup and toasts share the glass popover surface. Everything else is solid, including inputs, Select triggers, switches, checkboxes, dialogs, date triggers and sidebar rows. The owner has confirmed menus, the Select popup and toasts are glass. The composer panel has no glass layer in the file today; the owner is happy for it to be glass, so make it glass in FigCraft (workstream C) and in the app (B3).

## C. FigCraft file cleanup

Why: the layout lint reports zero problems but the structure lint, which nobody was watching, reports 996. The file has 115 component sets and 101 standalone components; 753 of 1,385 components have no instances. The design system page holds 33 sections, with a second, older set of sections (Buttons, Dialogs, Inbox, Routines and others) alongside the Foundations, Atoms, Molecules and Organisms ones.

- **C1. Pages.** Replace "00 · Design system" with a Design system divider and four pages (Foundations, Atoms, Molecules, Organisms), then a Screens divider, the screen pages, a Reference divider and References. Move each legacy section's components into the matching new page.
- **C2. One component per role.** Merge duplicates (Select 2, Dropdown 2, Menu 5, Dialog 2, Input 2). Delete components with no instances unless they are a state the app really shows; delete "reference only" and "draft" components and empty rows. Turn the 101 standalone components into sets or fold them into existing ones.
- **C3. One glass style.** 189 glass effects are not bound to the glass style and there are six parameter sets. Bind every glass layer to one effect style, add glass to the `Composer / Surface` panel, delete the Material=Opaque variants and the Toast material modes (no fallbacks in alpha), and remove stray background blurs from screens.
- **C4. Structure.** Fix the remaining lint findings: auto layout inside components (690), spacing off the scale (158), set names (33).
- **C5. Keep it clean.** Make the watchdog run the structure lint as well as the layout lint. Done for the workstream: both lints report zero, and every screen page still looks right. Compare page exports before and after; small differences are fine when they come from more consistent components and auto layout, but anything that looks worse or loses a state needs fixing.

## D. Architecture simplification

Why: production Rust is about 165,000 lines, with another 150,000 of tests. The reference agent's loop passes through about 5 hops from prompt to provider; Hull's passes through about 11, across an app-side data adapter, three wrapper chains and several admission layers. `docs/RUST.md` already says this machinery is off by default. Each task below deletes one piece of it. Read `references/pi-rust/crates/pi-agent/src/agent_loop.rs` first for the target shape. Tasks are ordered safest first.

- **D4. App data adapter.** Delete `app/src/runtime_data/` and call `Runtime` from views. The app still never names store types. About 3,000 lines plus 3,400 lines of adapter tests. Blocker found: the UI thread is not on Tokio, so views cannot call `Runtime` directly; every call needs the executor and shutdown-tracker hand-off the adapter provides. Delete `runtime/src/read_admission.rs` (the read tracker: 4-read cap, shutdown drain and cancellation, used only by the adapter) in the same change, and give the app one small Tokio bridge instead of per-file methods.
- **D5. Send and generate pipeline (remainder).** Merge `generate_operation` into `generate_inner` and `collect_provider_stream` into `collect_provider_stream_inner`. Keep invariant 3 and mid-run delivery (GOAL 5). `send_to_seat`, `generate_for_seat_message`, `prepare_dispatch`'s dispatch enum and the receipts struct are done.
- **D7. Revisions (remainder).** Routine pause and delete are last write wins (done). Still to decide per case: `expected_revision` on routine edit (the next-due projection embeds the revision), decision answers and triage (Away rules in `AGENTS.md`), todo and host MCP management. Keep it for file edits, skills and definitions that agents race on.
- **D8. Inbox data (remainder).** Production only ever creates single-hop, user-held decisions, so collapse `route_json`, `current_hop`, `current_holder_json` and the `InProgressElsewhere` inbox filter into the single user holder, then slim the remaining `decisions` columns (`ambiguous_triage_json`, `review_links_json`, `blocked_json` and others) to what the inbox shows and Away triage needs. Keep the Away rules in `AGENTS.md`. `advance_decision_route`, override reasons and `DecisionOverride` are done.
- **D9. Briefing tables.** Derive the briefing from `runs` and `decisions`; drop `activity`, `away_intervals` and `portable_definition_sources` if nothing else needs them. About 1,500 lines.
- **D10. Skills surface.** Merge skill discovery and management in runtime and app, and share one form component across the route dialog, skill install and routine editor. The install tool shows the pinned destination before any write, or fails without writing. About 2,500 lines.
- **D11. Fallbacks.** About 200 production lines mention a fallback. Keep the two `GOAL.md` asks for (provider route fallback on rate limits or outages, Exa/Tavily search fallback). For every other one, delete the second path and show the error instead: built-in and last-good model lists, popup and keyboard fallbacks, configured-credential fallbacks and the rest. Start with `grep -rni fallback crates/*/src`.
- **D12. Tests.** After each task above, delete tests that only pinned the removed machinery. Then review the largest app test files (`shell/chrome_tests.rs`, `startup_tests`, `seat_view/tests/send.rs`, `transcript/tests/history.rs`) and keep only tests of user behaviour.

## E. Match the app to FigCraft

Do this once, after B and C, on the signed Dev build with scratch data.

- **E1. Sweep (partly done).** Settings sidebar, select triggers, the model menu's empty state and the effort pill were fixed to match FigCraft. Voice, Tools and MCP match. Still to compare in light and dark in a real window (glass does not render offscreen): shell and navigation, project home and lifecycle, away and briefing, chat and transcript, file viewer, seat header, composer states, skills, learned, inbox, routines. Fix differences of 2 pt or more through shared components.
- **E2. Surfaces missing from FigCraft.** Known: the About window (`about.rs`, a macOS convention with no frame) and the quit confirmation (native alert). Design About in FigCraft from existing components and match it, or delete it; finish the list from the rest of the app.

## Open PRs carried into this list

Each of these was a draft that its author never ran. Rebase, make the named test pass (or delete it if it pins behaviour the PR removes on purpose), then squash-merge. Do them first in their workstream.

- **#6369 hide the root row for empty project trees.** Its new test `seat_view::file_tree::tests::empty_project_root_stays_out_of_tree_navigation` is not deterministic (work on a Tokio thread during a GPUI test). Any workstream.
