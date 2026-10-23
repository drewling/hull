## Slice
<!-- e.g. hull-v1/03-foundation, mini-requirement 2 -->

Plan item: <slice>/<id>
<!-- e.g. 03-foundation/F5c. Add new scope to that slice PLAN.md in this PR. Repeat this line for multiple items. -->

## What changed

## Proof
- [ ] Per-PR local gate for touched crates passes (docs/qa/test-plan.md, "Per-PR local gate"). CI runs the full workspace
- [ ] Checked against the slice SPEC
- [ ] DECISIONS.md updated for any call made without the owner
- [ ] Naming follows docs/CONVENTIONS.md. Dead code, stale tests and unused fixtures in the touched area are removed, with product acceptance coverage retained

## Merger
- [ ] After merging, run `docs/scripts/mission-status` on fresh main, then commit generated changes as `chore: sync mission status` (see docs/qa/test-plan.md). Do not hand-tick proof boxes.

## UI (delete if no visible change)
<!-- Rules: missions/hull-v1/slices/04-ui-and-seat-view/PLAN.md, "UI merge gate" -->
- [ ] Before and after captures from docs/scripts/ui-capture (origin/main base and this head), embedded inline below: light and dark 1280x800 (plus 760x480 if layout changed), realistic default fixture
- [ ] Each before/after pair is next to its pinned reference (Zeron 911ec56e or cited Mobbin)
- [ ] No placeholder or development copy visible
- [ ] Designer native grade requested (design.designer builds this head). Rows are Pass, Fail or Not graded, never Partial. Merge waits for an approving review
