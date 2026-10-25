# Slice 12 progress

## Current state

Planned on 2026-10-25, after slice 11. The [harness gap report](../../../../docs/research/harness-gaps.md) supplies the inventory and primary sources. No requirement or proof box is complete merely because this plan is merged. Work already in flight continues.

## Next

1. **Durable todos first.** Add the small core shape, Store persistence and Runtime `todo` read/update tool as one usable capability. Validate statuses and one active item, preserve stable seat identity across restart and reject stale updates without losing newer work. Use existing command receipts and events, not a second work queue.
2. **Show the saved plan.** Wire the Runtime projection into the seat view and lead oversight, with explicit empty/loading/error states. Feed that same projection to the open-todos nudge and compaction resume context. The nudge cannot bypass cancellation, human control or harness limits and must stop when work is finished or honestly blocked.
3. **Finish ordinary shell work.** Reuse the ordinary-tool implementation that lands before this slice. Close any remaining authored-command, output, background status and cancellation gaps in Runtime, keeping existing root checks and honest interrupted results after restart.
4. **Close actual tool reachability gaps.** Check the shared app/CLI bootstrap for file read, slice 10 edit/undo/search/list tools, shell, todo and configured MCP tools. Finish missing wiring, not a second implementation. Keep slice 10's unfinished obligations there, with links to shared evidence rather than marking them complete here.
5. **Demonstrate the whole flow.** Show a real seat planning, reading/editing/searching, running a command and finishing its todos, with matching seat/lead views. Exercise restart, an unfinished-plan nudge, cancellation and an explicit tool failure through the public paths. Reuse existing evidence and worthwhile behavior tests. Use a tiny real cheap-model prompt for the model path per AGENTS.md, then the existing designer/reviewer flow. No new test suite or gate is required by this planning PR.

## Acceptance gaps

- No persistent seat todo tool, seat/lead presentation or open-todos nudge has been demonstrated for this slice.
- Ordinary shell/background status, cancellation and restart behavior still need public-path evidence. Existing and in-flight implementations must be checked before assigning duplicate work.
- Shared app/CLI reachability for the essential built-ins and a configured MCP tool has not been shown as a complete flow.
- Every SPEC proof box remains unchecked until its running behavior is evidenced.

## Deferred

Hooks, skills, slash commands, web search and additional convenience/service tools stay in the V2 queue. Routine creation and the visible Schedule mode remain the existing slice 10 follow-ups. The [mission queue](../../PROGRESS.md#after-slice-11) owns the remaining acceptance, nits and documentation work after this slice.
