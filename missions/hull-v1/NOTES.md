# Hull v1 notes

Restart path: read `AGENTS.md`, then `docs/design/ia.md`, then the active slice's `PROGRESS.md` "Next" list. Take the first unclaimed step.

Reset 2026-10-23 21:23Z: every order, PR, branch, queue item, deadline or plan item from before this is void. Only what is on main counts.

- The original 12 slices follow the planned numeric order: 01 research and spec, 02 architecture, 03 foundation, 04 UI and seat view, 05 doing the work, 06 user model, 07 autonomy, 08 voice, 09 headless CLI, 10 harness tools, 11 UI polish pass, and 12 harness completeness. Acceptance remains incomplete for slices 04 to 12. Slice 12 has substantial implementation but retains acceptance gaps. Each original slice has a `SPEC.md` for what done means and a `PROGRESS.md` for current status and next steps. The acceptance and documentation queue is in [PROGRESS.md](PROGRESS.md#after-slice-11).
- Slice 13, Emergency stabilise, is the active owner-directed priority. Its plan is in [SPEC](slices/13-emergency-stabilise/SPEC.md), and its status is in [PROGRESS.md](PROGRESS.md).
- Tayo judges only the running app, at the Zed and Zeron bar.
- Decisions made for Tayo are in `DECISIONS.md`.
- Brand mark: the Hull icon is in `assets/icon/` (`Hull.icon`, `icon.svg`, same file as `Hull-Icon/Assets/icon.svg`). The sidebar already renders the H mark from `icon.svg`. Remaining placements are empty states, the splash and the sign-in callback page (slice 09 item 8). Add those in the PR that next touches those surfaces (ui-impl), small and in Zed/Zeron taste, not as a separate task. Keep it sharp at any size and theme-tinted for light and dark. Do not recolor or redraw it, and show a screenshot in the PR.

## Strip candidates

- Away briefing tool-activity projection (`crates/store/src/briefing.rs` and `crates/store/src/briefing/projection.rs`): per-page history rescans and effect lookups add work to derive facts already recorded in the journal and, where applicable, transcript. Simplify attribution while preserving the truthful return briefing, decisions, failures and uncertainty, project authorization, pinned high-water and cursor semantics, bounded paging, and redacted category/outcome output.

## Open nits

- Prompt context (`a1ad853c`, core-app-split, UI): reduce empty error-panel space without position jumps; improve Copy alignment/code weight, scroll-edge clipping and middle-truncated path tooltips. Designer approved corrected scrolling/error hierarchy in scoped native frames. Native slash typing, Copy/Retry activation and small-window proof remain open.

- Portable import notice (#838): designer accepted the native import outcome on October 29. On the next notice-component touch, align its edges with the content column or use a flush banner; make Dismiss a compact right-aligned ghost button with hover/focus styling rather than a separate loose text row. Light-mode observation only, not a dark verdict.

Parked review and design follow-ups. One line each: item, PR it came from, owner, UI or not. UI items go to slice 11. Non-UI items fold into the next PR that touches the file. Delete the line in the PR that fixes it. The reviewer keeps this list current.

- Away briefing activity: each page rescans event history twice and looks up effects per event, so memory is bounded but work scales with project history; successful-work attribution remains an open product gap. Follow-up to `fda6e034`, core-store-split, not UI.

- Reuse the shared ComposerPill when host Hull chat gains authorized project routing; the initial chat-only composer intentionally has no project chips or microphone. Host conversation increment, core-impl-3 and ui-impl, UI.
- Hull chat: align example chevrons, capture example hover/focus, and add inline Settings recovery for no-provider errors. Designer accepted light/dark empty and failed states at a05e21fb; these are nonblocking polish follow-ups, not proof of a real reply. core-impl-3, UI.
- Define a typed Runtime credential-resolution outcome before Project Home distinguishes credential blockers from other recovery states. Follow-up to #828, main-lead, not UI.
- Shortcuts: native-window confirmation of click-away cancellation is still pending; the rendered GPUI regression now covers the pointer path. #672, ui-impl-2, UI.
- Consider an optional chevron on the learned evidence Show all control. #846 follow-up, ui-impl-2, UI.

- README `learned.png` shows capture-seed text ("intentionally long capture example", "In review situation N"). The seed text is fixed in #478, so retake the image. #476, design-designer, not UI.
- README `composer.png` shows a "Model unavailable" chip. Consider a signed-in capture. #476, design-designer, not UI.
- README lists routine catch-up as "not there yet" while the code is on main. Re-check when slice 05 PROGRESS is refreshed. #476, design-designer, not UI.
- Project shell uses the project cwd and preserves allowlisted host HOME; isolated CLI child HOME propagation is verified. Retain this policy absent a product reason to change it; this is not a sandbox. #521/#569, core-impl-3, not UI.
- Unattended turn cap still has no app screen or CLI command to set it (docs say so). Landing now persists a note when the final response requests undispatched tools. #525, core-impl-3, not UI.

- An unsigned `cargo build --release -p hull-app` is refused by `scripts/ui-capture/capture.sh` (it needs an Apple Development signature). Either capture.sh signs it or the ui-capture README says to sign first. UI tooling, product-partner.
- Dev and staging builds past schema v54 (#1227) cannot be opened by older binaries ("could not open the Hull Store"). Do not mix binaries on one data dir. This one-way upgrade is accepted in alpha. product-partner.
- Clarify small-cap Anthropic truncation and thinking-budget diagnostics (Slice 09 Open nits). #569, core-impl-3, not UI.
- Determine whether the Luna proof needed token refresh or persisted it elsewhere; unchanged metadata is not refresh proof, and no new live auth run is authorized by this nit. #569, core-qa, not UI.
- Separate the project-home working/idle separator from the next status dot (comment 6406982407; also in PROGRESS item 5). #581, ui-impl-2, UI.
- Capture or manually verify the project-home status-chip tooltip (comment 6406982407). #581, ui-impl-2, UI.
- Replace the project-home role-first Seats list with the task-title-led wrapping chip strip (comment 6406982407; PROGRESS item 5). #581, ui-impl-2, UI.
- Inbox Refresh keyboard activation remains unverified. Native light/dark captures at `261b0aed` show forward Tab reaching options and the answer editor; the bounded `11552ec3` native sequence shows Shift-Tab from the selected row reaching choices. Retain the unreached Refresh acceptance scope (comment 6407780079). #589, ui-impl-2, UI.
- Model picker unavailable saved row: consider normal text ink for the saved disabled row and shorten its explanation to "No host default route configured". Designer accepted the visual fit at `11552ec3`; these are non-blocking follow-ups for the picker PR. ui-impl-2, UI.
- Match the Routines Run now pill and adjacent overflow button heights at 900 wide (comment 6408005105). #596, ui-impl-2, UI.
- Finish remaining raw Routines sizes, including editor widths; the page-frame 64/24/32 token fixes are already closed by #623. #596, ui-impl, UI.
- Resume catalog integration after the quality pass: uncapped Anthropic still defaults to 4096; document unknown-model fallback/logging, OpenAI no-cap coverage and the separately authorized Haiku proof. #597, core-qa, not UI.
- Remove duplicate first-load transcript messages: Loading transcript plus Loading transcript entries (comment 6409682153). #599, ui-impl, UI.
- Visually verify routine-editor and delete-dialog token changes; #622 checked them by diff only because its capture click did not open the editor. #622, design-designer, UI.
- Adopt shared list rows/stepping/age formatting in What Hull has learned where still hand-rolled. #635, ui-impl, UI.
- Replace remaining hand-rolled shell focus-cycle/seat-index clamps with the scoped shared navigation helpers. #635, ui-impl-2, UI.
- Extend shared loading/empty/error states to project home and seat view; Inbox now adopts the shared states, while #643 is Routines-only. #635/#643, ui-impl, UI.
- Restyle passive Hull/seat chips as metadata instead of bordered controls, unless a real action is supplied (comment 6416982452). #650, ui-impl-2, UI.
- Add an Inbox title or reposition the Runtime startup error so it reads as page content. #977, design-designer, UI.
- Add an actionable next step for users when startup Retry continues to fail. #977, design-designer, UI.
- Clarify the custom-day frequency chip's control affordance, show multi-day custom schedules, and capture custom-to-Daily/Weekdays, conflict/error, and keyboard states. #1013 follow-up, ui-impl, UI.
- Verify transcript Copy/Copied in light and dark themes, VoiceOver status announcement, keyboard scrolling and focus on a long code line, and short-code resting state for the reserved status gap and viewport border. No native UI proof yet. #1138, design-researcher, UI.
- Seat Work plan density: before delivery, capture light-mode release-app frames at 900px and 1280px for collapsed unblocked, first-load blocked expanded, failed Retry, and 15-item/300px-scroll states. Check collapsed `Blocked` visibility at META size or apply `status_waiting`. #1186, core-impl-2, UI.

Reconciled through #652 at merge `f5320758`: #580 closes the old #550 first-row focus nit; #615/#635 supply offscreen hover/held-press capture; #623 closes all #622 page-token follow-ups and the later named-64-token request; #621 closes its initial singular/banner/group-gap/raw-token notes; #629 closes #616 conflict wording, and merged Undo uses theme tokens; #650 closes #599 pending-control feedback and composer traversal. #652 delivers the selected-project event consumer, with reviewer-cleared retry and stale-selection regressions at `761b1bb9` and designer-attributed Home state update/busy evidence at `54bdbed6`. The follow-on A2 consumer change extends that same feed to selected Project Home metadata, Needs You, saved plans and selected SeatTodo plan projection. Its cursor-bearing seat snapshot is a lower-bound barrier, not an atomic composite: each section keeps independent failure and freshness state, and the page is acknowledged only after the required projections are available and applied. Broader A2 remains incomplete: global ProjectCreated/Archived/Reordered effects on project/sidebar lists and Inbox counts, Inbox/decision history, Routines, User Model and provider usage remain outside this selected-project batch. Startup, project switch/reselect, New Work project selection and explicit Retry loads remain as necessary baselines for independent reads. The separate 100 ms seat control-lease drain poll is not a project projection poll. No refresh path is proven safe to remove; main-lead owns the next scope decision.

Not on the list: #439 left no open nits (its last-run display shipped in #459).
