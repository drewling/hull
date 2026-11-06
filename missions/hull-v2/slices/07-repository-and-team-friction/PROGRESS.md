# Slice 07 progress

## Current state

On 2026-11-02, the assigned permanent path `.worktrees/lint-and-panics` was absent from Git's registered worktrees, with no matching local or remote branch. Restored that exact path from `origin/staging` and added a recovery instruction to `AGENTS.md`. `git worktree list --porcelain` confirms the path is registered. This fixes one observed worktree friction only; no other worktrees were changed and no broad inventory or slice acceptance is claimed.

On 2026-11-06, `rig seat status core-impl@hull` showed that the rebuilt core implementer will next launch in the shared checkout `/Users/light/Documents/GitHub/Hull` (`continuity outcome: rebuilt`; handover at 07:10Z). The active seat setting is also declared as `core.impl.cwd` in `~/.openrig/specs/hull-rig/rig.yaml`; the seat's registered permanent worktree `.worktrees/core-impl` exists, and Hull's boot context and team culture require implementers to use their own worktrees. The shared checkout had staged and unstaged changes across 43 tracked files and was 280 commits behind `origin/staging` when checked at 11:08Z. The proposed `rig seat set-cwd core-impl@hull --cwd /Users/light/Documents/GitHub/Hull/.worktrees/core-impl --reason "Use permanent seat worktree on rebuild"` was applied at 11:19Z after shell command substitution in a notification command. Read-only `rig seat status` at 11:20Z confirms the saved future launch directory is now `.worktrees/core-impl`; the current seat session remains running and was not relaunched or rebuilt. To revert the saved future launch directory: `rig seat set-cwd core-impl@hull --cwd /Users/light/Documents/GitHub/Hull --reason "Restore prior shared-checkout path"`.

At 11:22Z, read-only seat status showed `design-architect`, `design-designer`, `design-researcher`, `review-reviewer`, and `product-partner` also had the shared checkout as their saved future launch directory and reported `continuity outcome: rebuilt`. Each has a matching registered `.worktrees/<seat>` path, conflicting with `AGENTS.md`'s one-worktree-per-seat rule. `~/.openrig/specs/hull-rig/rig.yaml` declared the shared root for all five, making that authoritative spec the root cause; individual `set-cwd` overrides would drift from it. At 11:29Z, read-only `rig seat status` confirmed all five saved launch paths now match their permanent worktrees. The advisor also aligned the corresponding `cwd` declarations in `hull-rig/rig.yaml`, including `core.impl.cwd` with `.worktrees/core-impl`; main-lead remains on the shared root by owner choice. The advisor applied the authoritative and saved-seat corrections. This seat made no changes to rig.yaml or the other seats' settings and did not relaunch them. Main-lead routed the finding as a non-blocking item.

## Next, in order

1. Check for additional actual discoverability, build, test, or worktree friction and identify affected owners and authoritative sources.
2. Propose only further evidence-backed corrections and coordinate them without interrupting active work.
3. Verify consumers, links, scripts, and mission registrations for any further changes, then demonstrate the workflow and report remaining gaps.

## Open gaps

The broader inventory remains incomplete. The SPEC dropped the separate repository-process proof boxes. Fix concrete friction in existing work without adding a parallel documentation checklist.
