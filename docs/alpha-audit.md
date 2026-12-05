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

Why: sign-in is unreliable. Credentials live in the legacy Keychain, whose items trust the code signature of the build that wrote them. Dev builds are ad-hoc signed, so each rebuild is a new identity and the next token save fails (error -25244). After that, a receipt-and-gate machine between sign-in and model refresh discards errors and leaves a stale model list. The pi-rust and jcode references keep credentials in a 0600 file and re-read it; neither has this failure. Reference code: `references/pi-rust/crates/pi-ai/src/auth/` and `references/jcode/crates/jcode-base/src/auth/`.

- **A1. Credentials in a file.** The owner has approved this (see `DECISIONS.md`): one 0600 JSON file under the Hull data directory, directory 0700, atomic write, one lock. Replace `KeychainService` with a credential file store used by the API-key, Claude and ChatGPT stores; delete `keychain.rs`, the `KeychainAccessDenied` error and its recovery UI, and the `HULL_KEYCHAIN_SERVICE_SUFFIX` handling (tests use a temporary data directory). Done: sign in to Claude and ChatGPT with real accounts, rebuild the app, and both are still signed in; tokens never appear in logs or Debug output.
- **A2. One refresh transaction.** In `anthropic_oauth.rs` and `openai_siwc.rs`, refresh as lock, reload, refresh, save, in a spawned task so a dropped caller cannot lose a rotated token. Delete `oauth_file_lock.rs`. Done: a concurrent-refresh test shows one token request and the rotated token on disk.
- **A3. Sign-in ends with a plain model refresh.** Collapse `reconnect.rs` to: log in, save, clear that route's catalog cache, fetch models. Delete `ProviderReconnectReceipt`, `PendingReconnect`, the consumed flag and gates; stop discarding errors with `.ok()?`. Done: with `ScriptedProvider`, the first model list call after sign-in returns the new account's models, and a failure shows the provider's own message.
- **A4. One model catalog.** Rebase #6348 (model picker simplification) onto main, then finish it: keep one cache in `runtime/src/seat_model/catalog_cache.rs`, delete app-side discovery and caching (`app/src/model_picker/discovery.rs`, `discovery_denied_routes`, `discovery_retry_routes`, `CatalogGate`, `CatalogRequestIdentity`), and make the composer chip, picker and settings model page render one shared model menu. The picker reloads unconditionally when credentials change. Done: one model menu component; model code under 700 lines in the app; picker shows new models after sign-in without reopening; GOAL 18 state (current, pending, error) still survives restart. Expect about 4,000 production lines and 5,000 test lines removed.
- **A5. Codex callback.** Rebase or close #6370. Keep port 1455 (OpenAI fixes it). Serialize the callback tests with one mutex and show a specific message when the port is in use. Done: provider tests pass ten times in a row at default parallelism.
- **A6. Claude sign-in errors.** Add a paste-the-code fallback for when the callback is blocked, and distinct messages for denied, state mismatch and exchange refused. Done: sign-in completes with the callback blocked.

## B. Glass and shared surfaces

Why: FigCraft specifies one glass system: one native underlay (`control_glass.rs`, `NSGlassEffectView`) and a separate desktop blur for the sidebar. The owner has ruled out fallbacks in alpha: no opaque fallback surface; the system material handles the accessibility settings itself. The app has the one mechanism, but glass is an opt-in flag at each call site with three different hand-rolled opaque fallbacks, so some controls are glass that FigCraft draws solid.

The FigCraft masters that own a glass layer are the source of truth. On 2026-12-04 they were: `Control / Button` tones Default, Primary and Destructive (tone Quiet is solid); `Control / Segmented choice` selected segment; `Composer / Model selector`; `Composer / Effort selector`; `Composer / Run or schedule`; `Menu / Popover`; `Command palette`; `Inbox / Selected pill`; `Transcript / Follow latest`. Menus, the Select popup and toasts share the glass popover surface. Everything else is solid, including inputs, Select triggers, switches, checkboxes, dialogs, date triggers and sidebar rows. The owner has confirmed menus, the Select popup and toasts are glass. The composer panel has no glass layer in the file today; the owner is happy for it to be glass, so make it glass in FigCraft (workstream C) and in the app (B3).

- **B1. No glass fallback.** Delete the opaque fallback paths: the `control_glass::enabled` branches for accessibility settings, the per-site fallback colours (`chips.rs:66`, `chips.rs:234`, `decisions_view/presentation.rs:156`) and the variant swaps that go with them. Glass surfaces always use the native material; the app requires the macOS version that provides it. Done: no code path paints a substitute for glass.
- **B2. Glass follows the component, not the call site.** Re-read the glass masters from live FigCraft first. The shared Button decides glass from its tone (Quiet never); menus get it from the shared popover; the other masters above get it inside their shared component. Delete the 13 explicit `.glass()` calls and the code forcing glass onto Ghost buttons, and map the app's Outline and Secondary variants onto FigCraft's tones. Done: no view calls `.glass()`; a test asserts Quiet never requests it.
- **B3. Fix the mismatches.** Make every menu-like surface use the same glass popover (the combobox popup, composer model menu and project switcher currently have none). Find why the sidebar toggle in the top bar looks glass: it is a Quiet icon button, so suspect the full-height window backdrop view (`shell/render.rs:413`, `control_glass.m:38`) showing under the titlebar. Give the composer panel the shared glass underlay. Then walk the remaining glass call sites (attach button, attachment chip, voice controls) against their FigCraft masters. Done: each matches FigCraft on the Dev build in light and dark, and stays legible with Reduce Transparency on (system behaviour, no Hull code).
- **B4. One glass API.** Put backdrop, cutout and underlay behind one `control_glass` entry point and delete vendor code that is no longer called.
- **B5. Shared rows and buttons.** Replace the four hand-rolled menu rows (model menu, project switcher, effort menu) with the shared menu row, and route the 30 direct `Button::new` calls through `action_button`. Do the model menu part after A4.
- **B6. One notice.** One `Notice` type through the toast layer. Delete `ModelMenuNotice`, `ComposerRecoveryNotice`, `ProviderRecoveryToast`, `ProjectRootRecoveryFeedback` and `ArchiveRetry`; fold the two provider recovery modules into one "provider needs attention" notice. Fix the stale "Previous data saved as backup" notice here.

## C. FigCraft file cleanup

Why: the layout lint reports zero problems but the structure lint, which nobody was watching, reports 996. The file has 115 component sets and 101 standalone components; 753 of 1,385 components have no instances. The design system page holds 33 sections, with a second, older set of sections (Buttons, Dialogs, Inbox, Routines and others) alongside the Foundations, Atoms, Molecules and Organisms ones.

- **C1. Pages.** Replace "00 · Design system" with a Design system divider and four pages (Foundations, Atoms, Molecules, Organisms), then a Screens divider, the screen pages, a Reference divider and References. Move each legacy section's components into the matching new page.
- **C2. One component per role.** Merge duplicates (Select 2, Dropdown 2, Menu 5, Dialog 2, Input 2). Delete components with no instances unless they are a state the app really shows; delete "reference only" and "draft" components and empty rows. Turn the 101 standalone components into sets or fold them into existing ones.
- **C3. One glass style.** 189 glass effects are not bound to the glass style and there are six parameter sets. Bind every glass layer to one effect style, add glass to the `Composer / Surface` panel, delete the Material=Opaque variants and the Toast material modes (no fallbacks in alpha), and remove stray background blurs from screens.
- **C4. Structure.** Fix the remaining lint findings: auto layout inside components (690), spacing off the scale (158), set names (33).
- **C5. Keep it clean.** Make the watchdog run the structure lint as well as the layout lint. Done for the workstream: both lints report zero, and every screen page still renders the same as before the cleanup (compare page exports before and after).

## D. Architecture simplification

Why: production Rust is about 165,000 lines, with another 150,000 of tests. The reference agent's loop passes through about 5 hops from prompt to provider; Hull's passes through about 11, across an app-side data adapter, three wrapper chains and several admission layers. `docs/RUST.md` already says this machinery is off by default. Each task below deletes one piece of it. Read `references/pi-rust/crates/pi-agent/src/agent_loop.rs` first for the target shape. Tasks are ordered safest first; D1 to D3 can run in parallel with A.

- **D1. Evidence and JSON machinery.** Delete the Merkle commitments in `runtime/src/work_evidence_pages/` and the hand-written JSON validator and parser under `store/src/seat_view/run_queries/task_result_pages/json/`; page by row or with `serde_json` over a bounded read. Keep GOAL 20's disclosed truncation and cursor continuation. About 2,000 lines.
- **D2. Seat view projection.** Collapse the four `seat_view` layers (core, store, runtime, app) to two: store queries return the runtime DTOs. About 1,000 lines.
- **D3. Wake and command IDs.** Merge the five `wake_*` modules into one and replace `WakeRetryDecision` with a timer. Keep `CommandId` only for user commands held across pending and retry. Keep GOAL 7's single catch-up. About 1,000 lines.
- **D4. App data adapter.** Delete `app/src/runtime_data/` and call `Runtime` from views. The app still never names store types. About 3,000 lines plus 3,400 lines of adapter tests.
- **D5. Send and generate pipeline.** One `send_to_seat` method; merge `generate_for_seat_message`, `generate_operation` and `generate_inner`; merge `prepare_dispatch` and the two `collect_provider_stream` functions. Keep invariant 3 and mid-run delivery (GOAL 5). About 2,000 lines.
- **D6. Admission.** Delete `read_admission.rs`, store `generation_admission.rs`, `SeatModelAdmission` and the admission receipts. `pending_messages` becomes a plain crash-safe queue cleared when the turn starts. Keep invariant 3. About 1,500 lines plus the admission and replay tests.
- **D7. Revisions.** Keep `expected_revision` for file edits and definitions that agents race on; use last write wins for decisions, routines, settings and seats. About 2,000 lines.
- **D8. Inbox data.** Slim the `decisions` table (31 columns, 8 JSON blobs) and its workflow to what the inbox shows and Away triage needs. Keep the Away rules in `AGENTS.md`. About 2,000 lines.
- **D9. Briefing tables.** Derive the briefing from `runs` and `decisions`; drop `activity`, `away_intervals` and `portable_definition_sources` if nothing else needs them. About 1,500 lines.
- **D10. Skills surface.** Merge skill discovery and management in runtime and app, and share one form component across the route dialog, skill install and routine editor. The install tool shows the pinned destination before any write, or fails without writing. About 2,500 lines.
- **D11. Fallbacks.** About 200 production lines mention a fallback. Keep the two `GOAL.md` asks for (provider route fallback on rate limits or outages, Exa/Tavily search fallback). For every other one, delete the second path and show the error instead: built-in and last-good model lists, UTC time-zone fallback, popup and keyboard fallbacks, configured-credential fallbacks and the rest. Start with `grep -rni fallback crates/*/src`.
- **D12. Tests.** After each task above, delete tests that only pinned the removed machinery. Then review the largest app test files (`shell/chrome_tests.rs`, `startup_tests`, `seat_view/tests/send.rs`, `transcript/tests/history.rs`) and keep only tests of user behaviour.

## E. Match the app to FigCraft

Do this once, after B and C, on the signed Dev build with scratch data.

- **E1. Sweep.** For each of the 19 screen pages in FigCraft, compare the app in light and dark at the same size and state. Fix visible differences of 2 pt or more, or clearly different colour or ink, through shared components. Check list views (scroll continuation, Retry) in passing.
- **E2. Surfaces missing from FigCraft.** List every app surface with no FigCraft frame. For each: delete it from the app if it is not serving a `GOAL.md` capability, otherwise design it in FigCraft from existing components and then match the app to it.
- **E3. Release smoke test.** One short real-model run with the owner's provider on scratch data, as `GOAL.md` requires before a prerelease.

## Open PRs carried into this list

Each of these was a draft that its author never ran. Rebase, make the named test pass (or delete it if it pins behaviour the PR removes on purpose), then squash-merge. Do them first in their workstream.

- **B0a. #6362 quiet buttons without resting glass.** Fails `theme::tests::shared_glass_buttons_preserve_material_and_size_roles`: the test builds Ghost icon buttons and expects glass, which this PR removes on purpose. Point the test at a glass tone and fix its ink expectations.
- **B0b. #6353 transient toasts**, then **#6355** (refresh models after sign-in), **#6357** and **#6359** (recovery stays in view after a toast expires), which depend on it. #6355 alone fails `settings_view::providers::route_management::tests::failed_model_discovery_keeps_manual_retry_after_dismissal`. Together they fail `shell::startup_tests::failed_login_details_start_collapsed_and_expand_on_request`, `shell::startup_tests::toast_shelf_scrolls_in_a_short_window` and `settings_view::skills::tests::stale_discover_read_retry_does_not_run_after_page_exit`. A merged, compiling version of all three is on branch `triage/integrate`.
- **#6369 hide the root row for empty project trees.** Its new test `seat_view::file_tree::tests::empty_project_root_stays_out_of_tree_navigation` is not deterministic (work on a Tokio thread during a GPUI test). Any workstream.
- **#6348 model picker simplification.** Conflicts with the model refresh that landed; rebase in A4.
- **#6370 Codex Responses centralization.** Conflicts with newer Codex work on main; rebase or close in A5.
