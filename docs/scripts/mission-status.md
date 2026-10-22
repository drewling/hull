# Mission status workflow

`docs/scripts/mission-status` is a Python 3.9+ standard-library command. It does not judge work. It projects the authoritative `rig proof show hull:hull-v1 --json` readiness and GitHub merged PR records into reviewable repository files.

## Merger workflow

After merging a product/docs PR, start from fresh main with the normal authenticated `rig`, `gh` and Git environment:

```sh
git pull --ff-only origin main
docs/scripts/mission-status
python3 docs/scripts/test_mission_status.py
docs/scripts/mission-status --check
git add missions/hull-v1
git commit -m 'chore: sync mission status'
```

Inspect the diff before committing. A no-change refresh requires no commit. A status-only sync commit does not itself require another sync commit. Never edit generated blocks or hand-tick proof boxes. Do not change the immutable evidence or judgments to make a projection green. The script fetches main, reads `rig proof show hull:hull-v1 --json`, and reads `gh pr list --state merged` with a bounded 1,000-record limit. Hitting that limit fails rather than silently omitting history. Failures during input gathering or validation produce no generated writes.

## Offline CI and the snapshot choice

The committed input is `missions/hull-v1/status-snapshot.json`. It contains normalized per-item readiness, referenced evidence paths, SHA-256 fingerprints of the proof inputs, merged PR metadata, an observed main hash and the plan-rule merge boundary. No absolute machine paths, credentials or raw PR bodies are stored. Rig remains responsible for authorization, item/policy revisions and evidence validity. A separate conservative consistency guard reads each slice's retained judgment frontmatter offline: contiguous sequence order, per-item `previous` lineage, and the highest-sequence verdict for that item. It maps accept/reject/withdraw to accepted/rejected/withdrawn; an item without a judgment is pending. It never falls back to an earlier acceptance after withdrawal or uses timestamps or another item's newest receipt. This mirrors OpenRig `packages/daemon/src/domain/proof/judgments.ts` ledger/readSliceReadiness ordering, inspected 2026-10-22, without implementing a second full adjudicator.

Both refresh and `--check` reject a snapshot/rig item state that differs from that local latest verdict, even when every proof fingerprint matches. Live capture validates this before reading PR metadata or writing outputs. If branch-only judgments disagree with the rig projection reading main, the error says to **merge judgments first, then refresh on main**. The guard is deliberately fail-closed: if rig reports unknown because policy, item revisions or evidence changed, resolve/rejudge that issue before capturing rather than treating a raw acceptance as current authorization. Unsupported/ambiguous frontmatter, sequence gaps, duplicate fields and broken correction lineage also fail. Superseded journal files remain immutable history.

CI runs `python3 docs/scripts/mission-status --check` using only that committed snapshot plus repository files. It requires neither rig nor gh, no network, and no Git history. A fresh clone has all required inputs. The check validates the proof-input fingerprints, independently checks latest per-item verdict consistency, and compares regenerated text with committed outputs without writing. Changed/new/deleted judgment files, changed evidence, contract/policy changes, incorrect checkbox ticks and edited generated blocks fail visibly. Tick state is normalized for the fingerprint so ticking a SPEC cannot invalidate itself.

The offline guard additionally verifies each receipt's rig-compatible SHA-256 content ID and exact slice scope. Current receipts must match the current item text/revision, policy source/revision, authorized judge and whole-file evidence hashes. Superseded receipts retain their original valid content hashes and lineage without being rejudged against today's evidence. Parsing is a strict standard-library subset of the known rig frontmatter shape: unknown keys, types or nesting, YAML tags/anchors/aliases, block scalars and evidence fragments fail closed rather than being guessed. Wrapped plain/quoted reason strings from rig's writer are supported. No YAML dependency is installed.

This is an accidental-drift and casual-edit consistency guard, **not authentication or a security boundary against a malicious committer**. `rig proof show` on main remains authoritative, and refresh compares that projection before writing. PR review owns changes to receipts, policy, snapshots and the checker itself.

**Offline limit:** CI cannot discover a GitHub merge absent from the captured snapshot. The merger must refresh it after each merge. `updated_at` means last changed capture, and `main_hash` is the fetched main observed by that capture, not the self-referential hash of the future sync commit. Re-running with identical inputs preserves the timestamp and every output byte. A later main hash or changed evidence is a new capture, not timestamp-only churn. PR review is still responsible for the integrity of snapshot changes.

## Generated and authored surfaces

- Only `## Proof contract` checkbox marks in each slice SPEC are changed. Only `accepted` is ticked. Pending, unknown, rejected and withdrawn are unticked. Item text/order must match the captured rig projection or the command fails.
- Each slice PROGRESS gets a `mission-status:start` / `mission-status:end` HTML-comment block. Everything outside it remains hand-written history, byte-for-byte. The block distinguishes accepted proof from merged delivery.
- `status.yaml` uses the same markers as YAML comments. `generated_status` owns current slice state, merged PRs, plan delivery, capture time and main hash. The old manually authored items are retained as `historical_items`, not a competing current state map. JSON flow mappings inside this block are valid YAML 1.2 and avoid a CI dependency.
- Existing PLAN files get a marked delivery-status table; missing PLAN files, including 07/08, say **no plan yet**. Plan IDs come only from authored task tables headed `ID / wave`, `ID / dependency` or `Task / wave`, with first cells such as `F5c / follow-up`, never unrelated notes tables or the generated table. An optional authored `| Plan item | Delivery PRs |` mapping lists the required PRs for historical delivery. All listed PRs must be merged to mark that item done. Unmapped items remain open. Done is merged delivery, **not** SPEC acceptance or evidence that manual gaps disappeared.
- Historical PR attribution uses an explicit `## Slice` section first, then its `slice-NN/` branch. `status-config.json` records the few historical exceptions, including Slice 03 QA work authored on Slice 05 branches. Unassigned cross-mission/CI PRs are retained separately, never silently credited to a slice. New `Plan item` references are authoritative attribution.

## Plan rule and activation

Each new PR body includes a standalone line, for example:

```text
Plan item: 03-foundation/F5c
```

Short slice numbers (`03/F5c`) and a `hull-v1/` prefix are also accepted. Repeat the line for multiple items. Add a new task-table row to that slice PLAN.md in the same PR when scope is new. A reference into a missing PLAN fails once the rule applies; missing PLAN by itself is fine.

`status-config.json` pins **the PR introducing this rule**, not PR131. Before that PR merges, its snapshot boundary is unresolved and historical validation is not activated. The first post-merge refresh records its actual merge commit and UTC `mergedAt` from GitHub. Only PRs strictly later than that time are subject to item-existence validation. GitHub timestamps have one-second precision, so equal-second records remain exempt rather than retroactively rejecting ambiguous historical PRs. The check never uses judgment dates, wall clock, commit author dates or PR number ordering as a cutoff. Removing a previously recorded rule merge from a later capture fails closed.

Reviewer policy rejects missing `Plan item` lines on new PRs. The script validates **named references**, not the absence of a line, and intentionally tolerates old PRs before activation. The initial implementation PR sets its own PR number in the config before final review. No additional rollout PR is needed.

## Checks

```sh
PYTHONDONTWRITEBYTECODE=1 python3 docs/scripts/test_mission_status.py
python3 docs/scripts/mission-status --check
```

Tests cover tick/untick states, multiline proof items, preserved narrative, byte idempotence, malformed markers, changed/new evidence, missing plans, merged/open delivery, pre/post/equal-boundary PRs, scope added in the same PR, bounded history, failure-before-write and the real offline CLI with an empty PATH. The implementation also runs the real rig/GitHub refresh and a fresh-clone offline check before publication. No Cargo build is needed for these Python/docs-only changes.
