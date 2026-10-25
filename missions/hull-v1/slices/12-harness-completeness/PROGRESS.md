# Slice 12 progress

## Current state

Planned on 2026-10-25, after slice 11. The [harness gap report](../../../../docs/research/harness-gaps.md) supplies the inventory and primary sources. No requirement or proof box is complete merely because this plan is merged. Work already in flight continues.

Build seams checked against main `0420620c` on 2026-10-25. Steps below are seat-sized capability handoffs, not assignments to particular people. The lead assigns owners. Paths marked new are proposed modules, not existing APIs. Keep the same SOP, one capability PR with its tests and progress update, and the existing review/designer process. Do not add gates or duplicate in-flight shell work.

## Next, in order

1. **Todo Store and Runtime tool.**
   - Files: new `crates/core/src/todo.rs`, `crates/store/src/todo.rs` and `crates/runtime/src/todo.rs`, registered through their `lib.rs` files; schema/persistence changes follow `crates/store/src/persistence.rs` and the existing Store migration convention. Register the native tool through `crates/runtime/src/tools.rs` and the shared Runtime tool path.
   - Build: stable project/seat plan, stable item IDs, four statuses, blocked reason, complete-plan validation and one active item for unfinished work. Save state, event and command receipt atomically; check exact replay before current revision. Return the persisted projection, including revision, for own-seat updates and trusted lead reads. Tool arguments or display labels cannot grant another seat's identity. This is not a second task queue.
   - Done check: through Runtime, save/read a plan, retry the same command without duplicates, reject a stale replacement without losing newer work, restart and read the same stable-seat plan. Invalid resulting plans leave the prior state unchanged. Reuse worthwhile behavior tests and record the public result in the PR.
   - Step 1 implementation: `feat/seat-todos-persistence` adds Core plan validation, an atomic Store projection/event/receipt with replay and revision checks, and a Runtime `todo` read/replace tool scoped from trusted run context. Store reopen/replay and validation tests plus a provider tool round-trip cover this handoff. Lead presentation and open-todos continuation remain later steps.
2. **Seat view and lead visibility.**
   - Files: new `crates/app/src/runtime_data/todo.rs` and the actual adapter registration in `crates/app/src/runtime_data/bootstrap.rs` / `mod.rs`; `crates/app/src/seat_view.rs`, `crates/app/src/project_home.rs` and `crates/app/src/runtime_data/project_home.rs` for the existing seat/lead presentation. Extract a focused todo view module rather than growing the seat view file.
   - Build: consume step 1's projection for current item, completed/total progress and blocker. Lead reads use the same Runtime projection, never a copied authoritative list. Keep empty/loading/error states explicit and use existing theme/reference patterns.
   - Step 2 delivered: #507 adds the trusted host-scoped Runtime read. This PR adds `crates/app/src/runtime_data/todo.rs` and a focused `crates/app/src/seat_todo_view.rs`, embeds the seat panel in the seat view, and shows the same saved projection for each seat on project home. Both views expose empty, loading and failed-read states; the seat can refresh its own plan. Capture fixtures use real Store data.
   - UI review follow-up: the seat plan now uses a compact expandable summary, a scrollable step list with an overflow cue, explicit blocked/completed styling, and actionable failed-read copy. Project home omits seats with no saved steps. Current-build captures cover 900px light/dark stress data, empty and failed-read states, and project home. Designer regrade passed on #514 at 637f890; this follow-up resolves its four polish notes. The Tab-focus note remains open.
   - Done check: update a real seat plan and see the same saved items in that seat's view and lead oversight, including after restart. Capture populated, empty and failed-read states in the running app; mouse and keyboard paths follow the normal designer review.
3. **Open-todos nudge and resume context.**
   - Files: new `crates/runtime/src/todo.rs` helper, the provider completion/tool loop in `crates/runtime/src/lib.rs`, and existing context assembly using `crates/core/src/context.rs`. Use the same persisted projection from step 1.
   - Build: before ordinary completion, unfinished work adds labelled harness context asking for continuation or an honest blocker. It is not a fabricated user message or a fresh wake. Carry the saved plan into compaction/resume. Check cancellation, human control and terminal turn/cost/loop stops before any continuation; do not reset their budgets. A blocker ends the nudge cycle honestly rather than repeatedly calling the model.
   - Done check: unfinished work nudges, completion removes the nudge, a blocker is visible, and cancellation/control/terminal stops cause no extra dispatch. Restart retains the plan without an automatic repeated wake. Use existing model-path evidence with one tiny real cheap-model call where required, not a new acceptance suite.
4. **Ordinary shell and background work.**
   - Files: reuse `crates/runtime/src/tools.rs` process registration and limits; extract shell/task-handle execution into a focused Runtime module if needed, wired from `crates/runtime/src/lib.rs`. Shared shutdown/cancellation owns child cleanup. Inspect the ordinary-tool PR landing before this step and only fill its remaining gaps.
   - Build: model-authored commands from the checked project working directory, honest stdout/stderr/exit status, stable background handles, bounded output/status reads and cancellation. Keep existing root/run/control checks and three ask-first limits, without per-action approval for ordinary work. Never blindly relaunch an uncertain process after restart.
   - Done check: a command succeeds and one fails with actual exit/output; start a long command once, read its status/output, cancel it and observe owned-process cleanup. Restart shows an honest interrupted/uncertain result rather than success or duplicate execution. Reuse the merged ordinary-tool evidence where it proves these paths.
   - Step 4 evidence: #494 covers project-root command execution and long-running foreground shell behavior. This change adds stable run-scoped background handles, bounded reads, observed completion/exit status, cancellation with confirmed cleanup, run-end cleanup, and honest unavailable-handle behavior after restart. Public Runtime provider-loop tests cover cancellation, large stdout/stderr with nonzero exit, and restart without relaunch; `ShellTasks` tests cover run/project/owner fencing.
5. **Shared app/CLI reachability and whole-flow proof.**
   - Files: `crates/runtime/src/host_config.rs`, `crates/runtime/src/cli.rs`, `crates/app/src/runtime_data/bootstrap.rs`, and Runtime native/MCP registration in `crates/runtime/src/tools.rs` / `lib.rs`.
   - Build: app and CLI expose the same project read, slice 10 edit/undo/search/list, shell, todo and configured MCP capabilities through Runtime. Finish missing registration or execution, not a second implementation. Slice 10 keeps its own unfinished obligations and receives links to shared evidence.
   - Done check: a real seat plans, reads/edits/searches/lists, runs a command and finishes its todos through public app and CLI paths, with matching saved seat/lead progress and transcript results. Call one configured MCP tool and show an explicit unavailable/failure outcome. Reuse restart, nudge and cancellation evidence from earlier steps and one tiny real cheap-model run per AGENTS.md. Record remaining gaps honestly, with normal review and UI evidence, no new gate.

## Acceptance gaps

- Durable seat todo plans and the Runtime seat-scoped read/replace tool are implemented and tested. The trusted host-scoped Runtime read is implemented. The seat and project views present the saved projection; #520 adds the four design polish follow-ups, corrects GPUI's negative scroll offset handling, and adds deterministic cue/retry tests. Regrade is pending. Open-todos nudge is still pending.
- Ordinary shell execution evidence is in #494. Background lifecycle evidence is added here: public Runtime tests cover bounded reads, stdout/stderr and exit status, cancellation and process cleanup, and restart without duplicate execution.
- Shared app/CLI reachability for the essential built-ins and a configured MCP tool has not been shown as a complete flow.
- Every SPEC proof box remains unchecked until its running behavior is evidenced.

## Deferred

Hooks, skills, slash commands, web search and additional convenience/service tools stay in the V2 build queue. Routine creation and the visible Schedule mode remain the existing slice 10 follow-ups. The [mission queue](../../PROGRESS.md#after-slice-11) owns the remaining acceptance, nits and documentation work after this slice.
