# Hull worktree and branch cleanup audit

**Snapshot date:** 2026-10-21. The filesystem inventory was captured at 16:35 UTC (10:35 CST), before the authorized cleanup below. GitHub PR states were refreshed at 16:44 UTC. **Audit base:** `origin/main` at `74f4b51` (PR #92 merge). **Owner:** `design.researcher`.

## Method and limits

- Compared `git worktree list --porcelain`, `git branch`, and `gh pr list --state all --limit 500 --json number,title,state,headRefName,headRefOid,baseRefName,mergedAt,closedAt,url,author`.
- At PR refresh, GitHub reported **94 PRs: 91 merged, 1 closed, 2 open**. There were **59 local branches** whose exact branch name matched a merged or closed PR head.
- The initial filesystem inventory had **40 `.worktrees` entries**. Worktree rows include checked-out branch or detached SHA, direct PR match when exact, and dirty-file count. Detached worktrees are matched by exact PR head SHA only. No exact match means the audit does not infer a PR from a folder name.
- Git and GitHub identify commits/branches and the GitHub author account, not the OpenRig seat that owned a checkout. Owner labels below are based on direct task handoffs when available, otherwise marked **inferred** from explicit review/QA/worktree naming, or **unknown**. Unknown means not established by the inspected durable records, not unowned.
- This is a point-in-time audit. Other seats' worktrees and branches were not modified.

## Worktree inventory

Owner notation: **confirmed** = directly established by task handoff/context; **inferred** = name or task type only; **unknown** = seat ownership is not established. Dirty count is the number of porcelain-status lines at snapshot time.

| `.worktrees` entry | Checkout | HEAD | Direct PR state | Owner | Dirty | Disposition |
|---|---|---|---|---|---:|---|
| `adapter-p3-sweep` | `slice-03/adapter-p3-sweep` | `1c60a36` | No direct match | design.researcher, confirmed | 5 | Retained. Uncommitted files, no PR; not safe to remove. |
| `adr-accept` | `slice-02/adr-accept` | `8ac9232` | #13 merged | design.architect, inferred | 0 | Retained, owner not confirmed. |
| `architect-f5a2-review` | detached | `4a86843` | #79 merged | design.architect, inferred | 2 | Retained. |
| `architect-mcp89-review` | detached | `e550656` | #89 merged | design.architect, inferred | 1 | Retained. |
| `architect-pr92-review` | detached | `4aa4763` | #92 merged | design.architect, inferred | 0 | Retained. |
| `architect-pr94-review` | detached | `d28632a` | #94 open | design.architect, inferred | 0 | Retained. |
| `architect-provider-review` | detached | `78f48d7` | #66 merged | design.architect, inferred | 2 | Retained. |
| `architect-ui70-review` | detached | `9b2da69` | No exact PR-head match | design.architect, inferred | 0 | Retained. Folder label is not treated as proof of PR association. |
| `architecture` | `slice-02/architecture` | `4038cd1` | #6 merged | design.architect, inferred | 0 | Retained, owner not confirmed. |
| `ci` | `slice-02/ci` | `b693d49` | #8 merged | unknown | 0 | Retained. |
| `coordinator-current` | detached | `879b43a` | No exact PR-head match | unknown | 0 | Retained. |
| `core-2` | `slice-03/providers-adapter-usage` | `15745ac` | #42 merged | core.impl-2, inferred | 0 | Retained, owner not confirmed. |
| `core-store` | `slice-03/core-store` | `77cb39e` | #21 merged | core.impl, inferred | 0 | Retained, owner not confirmed. |
| `f1-interface-final` | detached | `77cb39e` | #21 merged | unknown | 0 | Retained. |
| `f1-interface-review` | detached | `4d044d6` | No exact PR-head match | unknown | 0 | Retained. |
| `f2b-core-contract` | `slice-03/f2b-core-contract` | `a670ec7` | No exact PR-head match | unknown | 0 | Retained. |
| `f2b-qa-integration` | `slice-03/f2b-qa-integration` | `276aafa` | No exact PR-head match | core.qa, inferred | 0 | Retained. |
| `f3b-anthropic` | `slice-03/f3b-anthropic` | `3391f5b` | #54 merged | design.researcher, confirmed | 0 | Removed after snapshot; clean and owned by this seat. Local branch removed too. |
| `f3b-openai` | `slice-03/f3b-openai` | `c65bbed` | #62 merged | design.researcher, confirmed | 0 | Removed after snapshot; clean and owned by this seat. Local branch removed too. |
| `f5a2-qa-pr79` | `slice-05/f5a2-acceptance` | `caa3277` | #86 merged | core.qa, inferred | 0 | Retained, owner not confirmed. |
| `f5b` | `slice-03/f5b` | `cf69802` | #93 open | core.impl-2, confirmed | 1 | Retained; active PR/work. |
| `f5b-store-needs` | `slice-03/f5b-store-needs` | `0cd792d` | No exact PR-head match | design.researcher, inferred | 0 | Retained; no PR match. |
| `foundation-design` | `slice-03/design` | `f15c367` | #14 merged | design.architect, inferred | 0 | Retained, owner not confirmed. |
| `goal13` | `slice-03/goal13` | `48ff30a` | #19 merged | unknown | 0 | Retained. |
| `mcp` | `slice-03/mcp` | `9f58a10` | #27 merged | unknown | 0 | Retained. |
| `mcp-p3` | `slice-03/mcp-p3` | `a30ab08` | #40 merged | unknown | 0 | Retained. |
| `mcp-p3-final` | `slice-03/mcp-p3-final` | `10878a7` | #43 merged | unknown | 0 | Retained. |
| `mobbin-gap` | `slice-01/mobbin-gap` | `22a32d3` | #11 merged | design.researcher, confirmed | 0 | Removed after snapshot; clean and owned by this seat. Local branch removed too. |
| `pin-sweep` | `slice-01/pin-sweep` | `e06333e` | #9 merged | core.impl, confirmed | 0 | Retained, owner not confirmed as an available worktree. |
| `provider-p3` | `slice-03/provider-p3` | `4aa4763` | #92 merged | design.researcher, confirmed | 0 | Removed after snapshot; clean and owned by this seat. Local branch removed too. |
| `research-a` | `slice-01/research-a` | `81629dd` | #4 merged | design.researcher, inferred | 0 | Retained; seat ownership not confirmed. |
| `research-c` | `slice-01/research-c` | `c3de94f` | #3 merged | design.researcher, confirmed | 0 | Removed after snapshot; clean and owned by this seat. Local branch removed too. |
| `research-c-fixes` | `slice-01/research-c-fixes` | `fbef5d8` | #7 merged | design.researcher, confirmed | 0 | Removed after snapshot; clean and owned by this seat. Local branch removed too. |
| `store-f2a` | `slice-03/store-f2a` | `0f496f5` | #31 merged | unknown | 0 | Retained. |
| `store-f2b` | `slice-03/store-f2b` | `02d10f6` | #53 merged | core.impl, inferred | 0 | Retained, owner not confirmed. |
| `toolcall-deser-validation` | `slice-03/toolcall-deser-validation` | `8483d1b` | #57 merged | core.impl, inferred | 0 | Retained, owner not confirmed. |
| `toolkit` | `slice-01/toolkit` | `bccd089` | #1 merged | design.researcher, inferred | 0 | Retained; seat ownership not confirmed. |
| `u0-measurement-harness` | `slice-04/u0-measurement-harness` | `9b2da69` | #87 merged | ui.impl, inferred | 0 | Retained, owner not confirmed. |
| `u3-command-palette` | `slice-04/u3-command-palette` | `d28632a` | #94 open | ui.impl, inferred | 0 | Retained; active PR/work. |
| `ui-plan` | `slice-04/plan` | `c4df1b6` | #18 merged | design.designer, inferred | 0 | Retained, owner not confirmed. |

**Audit worktree:** `.worktrees/worktree-audit`, branch `slice-03/worktree-audit`, created from `origin/main` at `74f4b51`; owner `design.researcher` (confirmed), clean at creation. It is not part of the 40-entry baseline above and will have this report's PR once opened.

### Post-snapshot delta

A follow-up inventory at 17:05 UTC found `.worktrees/f5b-store`, which was not present in the 16:35 UTC baseline: branch `slice-03/f5b-store`, HEAD `74f4b51`, no exact PR match, **2 dirty status entries** at that observation, owner `core.impl` (confirmed by the lead's Store ownership instruction). Final verification at 17:10 UTC saw **3 dirty status entries** as work continued. The checkout was retained and not inspected beyond Git metadata. The current 36 `.worktrees` entries comprise the 40-entry baseline minus the six researcher-owned clean checkouts removed below, plus the audit checkout and this later-observed Store checkout.

The PR list refreshed after opening this audit PR contains **95 PRs: 91 merged, 1 closed, 3 open**. PR #95 (`slice-03/worktree-audit`) is open. The 59 merged/closed local branches listed below describe the pre-cleanup baseline; **53 remain locally** after the six authorized local branch deletions.

## Local branches whose PR was merged or closed

This is the complete baseline set of 59 local branches matched by exact `headRefName` to a merged or closed PR. “Worktree” identifies the checkout at snapshot time; `none` means no attached worktree was found. Owner labels follow the evidence rule above. Branches removed after snapshot are marked accordingly. State `CLOSED` is distinct from `MERGED`.

| Local branch | PR | State | Worktree at snapshot | Owner |
|---|---:|---|---|---|
| `ci/self-hosted-local-toolchain` | #90 | MERGED | none | unknown |
| `ci/self-hosted-runner` | #88 | MERGED | none | unknown |
| `goal/req-13-light-footprint` | #17 | MERGED | none | unknown |
| `slice-01/mobbin-gap` | #11 | MERGED | `.worktrees/mobbin-gap` (removed after snapshot) | design.researcher, confirmed |
| `slice-01/pin-sweep` | #9 | MERGED | `.worktrees/pin-sweep` | core.impl, confirmed |
| `slice-01/research-a` | #4 | MERGED | `.worktrees/research-a` | design.researcher, inferred |
| `slice-01/research-b` | #5 | MERGED | none | design.researcher, inferred |
| `slice-01/research-b-citation-fix` | #10 | CLOSED | none | design.researcher, inferred |
| `slice-01/research-c` | #3 | MERGED | `.worktrees/research-c` (removed after snapshot) | design.researcher, confirmed |
| `slice-01/research-c-fixes` | #7 | MERGED | `.worktrees/research-c-fixes` (removed after snapshot) | design.researcher, confirmed |
| `slice-01/toolkit` | #1 | MERGED | `.worktrees/toolkit` | design.researcher, inferred |
| `slice-02/adr-accept` | #13 | MERGED | `.worktrees/adr-accept` | design.architect, inferred |
| `slice-02/architecture` | #6 | MERGED | `.worktrees/architecture` | design.architect, inferred |
| `slice-02/ci` | #8 | MERGED | `.worktrees/ci` | unknown |
| `slice-02/workspace` | #12 | MERGED | none | unknown |
| `slice-03/acceptance` | #20 | MERGED | none | core.qa, inferred |
| `slice-03/core-store` | #21 | MERGED | `.worktrees/core-store` | core.impl, inferred |
| `slice-03/decisions-f5a1` | #61 | MERGED | none | unknown |
| `slice-03/design` | #14 | MERGED | `.worktrees/foundation-design` | design.architect, inferred |
| `slice-03/design-followup` | #16 | MERGED | none | unknown |
| `slice-03/f2b-recovery-contract` | #37 | MERGED | none | unknown |
| `slice-03/f3b-anthropic` | #54 | MERGED | `.worktrees/f3b-anthropic` (removed after snapshot) | design.researcher, confirmed |
| `slice-03/f3b-openai` | #62 | MERGED | `.worktrees/f3b-openai` (removed after snapshot) | design.researcher, confirmed |
| `slice-03/f6-foundation-gate` | #59 | MERGED | none | unknown |
| `slice-03/final-facade-sync` | #38 | MERGED | none | unknown |
| `slice-03/goal13` | #19 | MERGED | `.worktrees/goal13` | unknown |
| `slice-03/mcp` | #27 | MERGED | `.worktrees/mcp` | unknown |
| `slice-03/mcp-p3` | #40 | MERGED | `.worktrees/mcp-p3` | unknown |
| `slice-03/mcp-p3-final` | #43 | MERGED | `.worktrees/mcp-p3-final` | unknown |
| `slice-03/proof-judgments` | #58 | MERGED | none | unknown |
| `slice-03/proof-policy` | #55 | MERGED | none | unknown |
| `slice-03/provider-correlation` | #22 | MERGED | none | unknown |
| `slice-03/provider-p3` | #92 | MERGED | `.worktrees/provider-p3` (removed after snapshot) | design.researcher, confirmed |
| `slice-03/provider-route-contract` | #33 | MERGED | none | unknown |
| `slice-03/providers-adapter-usage` | #42 | MERGED | `.worktrees/core-2` | core.impl-2, inferred |
| `slice-03/providers-f3a` | #23 | MERGED | none | unknown |
| `slice-03/providers-policy-p3` | #35 | MERGED | none | unknown |
| `slice-03/providers-retry-after` | #32 | MERGED | none | unknown |
| `slice-03/providers-routing` | #30 | MERGED | none | unknown |
| `slice-03/qa-prep` | #29 | MERGED | none | core.qa, inferred |
| `slice-03/queue-event-contract` | #25 | MERGED | none | unknown |
| `slice-03/receipt-evidence-clarity` | #39 | MERGED | none | unknown |
| `slice-03/runtime-snapshot-contract` | #56 | MERGED | none | unknown |
| `slice-03/store-f2a` | #31 | MERGED | `.worktrees/store-f2a` | unknown |
| `slice-03/store-f2b` | #53 | MERGED | `.worktrees/store-f2b` | core.impl, inferred |
| `slice-03/toolcall-deser-validation` | #57 | MERGED | `.worktrees/toolcall-deser-validation` | core.impl, inferred |
| `slice-03/usage-persistence-contract` | #45 | MERGED | none | unknown |
| `slice-03/usage-revision-followup` | #46 | MERGED | none | unknown |
| `slice-04/plan` | #18 | MERGED | `.worktrees/ui-plan` | design.designer, inferred |
| `slice-04/u0-measurement-harness` | #87 | MERGED | `.worktrees/u0-measurement-harness` | ui.impl, inferred |
| `slice-04/u1-handoff` | #28 | MERGED | none | unknown |
| `slice-04/ui-performance-targets` | #26 | MERGED | none | unknown |
| `slice-05/f5a2-acceptance` | #86 | MERGED | `.worktrees/f5a2-qa-pr79` | core.qa, inferred |
| `slice-05/plan-contract-followup` | #44 | MERGED | none | unknown |
| `slice-05/work-plan` | #41 | MERGED | none | unknown |
| `slice-06/design-wording` | #51 | MERGED | none | unknown |
| `slice-06/plan-review-followup` | #50 | MERGED | none | design.designer, inferred |
| `slice-06/user-model-plan` | #47 | MERGED | none | unknown |
| `spike/gpui` | #15 | MERGED | none | unknown |

## Cleanup performed and outstanding

- Removed **only six clean worktrees and local branches** whose ownership by `design.researcher` was confirmed and whose PRs were merged: `f3b-anthropic` (#54), `f3b-openai` (#62), `provider-p3` (#92), `mobbin-gap` (#11), `research-c` (#3), and `research-c-fixes` (#7). Their corresponding remote branches were not deleted.
- No other seat's worktree or branch was deleted or changed.
- Retained my own `.worktrees/adapter-p3-sweep` because it has five uncommitted modified files and no matching PR. Preserving that work is safer than discarding it as part of an audit.
- PR #93, #94, #95 and any worktree/branch with an open PR remain active and are not cleanup candidates based on this snapshot.
- Several branches with merged/closed PRs have no local worktree, and many have no durable seat owner attribution. They are listed above for their owners or lead to decide; this report does not delete them.
