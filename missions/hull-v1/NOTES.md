# Hull v1 notes

## Restart path

Read `AGENTS.md`, then [mission PROGRESS](PROGRESS.md), then the active slice's `SPEC.md` and `PROGRESS.md`. Take the first authorized, unclaimed next step. Queue items route ownership and pickup; they do not replace slice acceptance records.

## Active priorities

Follow [mission PROGRESS](PROGRESS.md): Slice 14 is first, then open V1 acceptance boxes, then V2 in its listed order, followed by refreshed user-facing docs and screenshots. Do not use reset-era orders or historical slice ordering to override current progress.

## Open nits

- Hull mark is still missing from some empty states, splash and sign-in callback; add it when those surfaces are next touched, with a screenshot. Owner: ui-impl, UI.
- Remove the empty top gutter from captured Hull windows. Follow-up to `77c972fd2`. A fresh shared-dev `workbench.scn` capture on 2026-11-08 reproduces a blank top strip. The shell unconditionally renders a 28-point titlebar, with an empty right side when no seat is selected; HullConversation also has no selected-seat header. This is a plausible source, not a confirmed cause: the capture shows the no-project route, not HullConversation. Verify the actual chat route in shared dev before changing the titlebar or native window setup. Owner: ui-impl, UI.
- Hull chat: align example chevrons, capture hover/focus, and add inline Settings recovery for no-provider errors. Existing empty/failed-state review is not proof of a real reply. Owner: core-impl-3, UI.
- Shortcuts #672: native-window confirmation of click-away cancellation remains pending; the rendered GPUI regression covers the pointer path. Owner: ui-impl-2, UI.
- Consider an optional chevron on the Learned evidence Show all control (#846). Owner: ui-impl-2, UI.
- README #476: retake `learned.png` without capture-seed text, consider a signed-in `composer.png`, and correct the routine catch-up wording. Owner: design-designer, docs.
- The unattended turn cap has no app screen or CLI command to set it; landing now persists a note when a final response requests undispatched tools (#525). Owner: core-impl-3, product.
- `scripts/ui-capture/capture.sh` refuses an unsigned `cargo build --release -p hull-app`; either sign it or document the required signing step. Owner: product-partner, tooling.
- Project Home #581: separate the working/idle divider from the next status dot and capture or verify the status-chip tooltip. Owner: ui-impl-2, UI.
- Model picker unavailable saved row: consider normal text ink and shorter copy, “No host default route configured.” Owner: ui-impl-2, UI.
- Resume model catalog integration after the quality pass: uncapped Anthropic defaults to 4096; cover unknown-model fallback/logging, OpenAI no-cap behavior and the separately authorized Haiku proof (#597). Owner: core-qa, product.
- Adopt shared list rows/stepping/age formatting in Learned (#635), replace remaining hand-rolled shell focus-cycle/seat-index clamps (#635), and restyle passive Hull/seat chips as metadata unless actionable (#650). Owners: ui-impl and ui-impl-2, UI.
- Extend shared loading/empty/error states to project home and seat view; Inbox uses them, and #643 covers Routines only (#635/#643). Owner: ui-impl, UI.
- Project Home #977: place startup errors as page content and keep an actionable next step when Retry fails. Owner: design-designer, UI.
- Compaction divider display nits from merged PR #1800: whole Lead screen scored 9.3 with no hold on shared-dev `df28f5498` (contains `e6a388b3`); PR merged to staging as `14e2e1ea7`. Remaining: both dividers show the same minute, tool cards show only a line count and indent content about 36px, and there is about 130px of empty space above the composer. Dark/narrow and other listed states were not shown. Owner: ui-impl, UI.
- Main-lead scope question: does the selected-project event consumer need a broader A2 feed for global project changes, Inbox/decision history, Routines, User Model and provider usage? Current evidence does not justify removing startup, project-switch/reselect, New Work or Retry reads, or the separate seat control-lease poll. No refresh path is proven safe to remove.
- Repo sweep (5 Nov 2026): the code has no real TODO or FIXME comments. There are 90 git stashes from 23 Oct to 5 Nov, 19 of them on branches whose PR merged and 4 on closed PRs. Stashes and unmerged remote branches belong to their seats and were not touched; seats drop their own. Owner: each seat, process.
- Seat tool card stays “Running” after Stop (found 5 Nov on shared dev `512ed5ee`). PR #1810 adds focused Runtime/Store cancellation regressions at `a93a7641c`; visual verification of the cancelled card and current hook-timeout presentation remains open. Coordinate with #1805 and retest on a build that contains it. Owner: ui-impl, UI.
- Cache hit rate and savings: one muted line on the context ring tooltip, spec merged in #1770, build not shipped. Slice 10 box stays open. Owner: ui-impl, UI.
- Provider connection paths never run in the app: sign-in cancellation, partial success, existing configuration, draft kept across sign-in. Needs an approved route. Owner: core-app-split, product.
- Queue state (5 Nov 2026, from design-researcher): New Work with no provider waits on Project Home title/retry, which waits on the Inbox preview (ui-impl-2). One row waits on an unlocked desktop session. The slice 11 Edit/retry row is still in progress, and its body wrongly says #1790 is open; #1790 merged 5 Nov at `dd3cf329`. Queue acceptance is separate from PR merge. Owner: ui-impl-2, core-app-split.
