# Progress: User model

State: in progress. The user-model contract is in [docs/architecture/user-model.md](../../../../docs/architecture/user-model.md).

External import is out of scope. Learned has no import UI. The separate Runtime/Store file-import APIs and `ImportedAttributed` evidence-write path were removed, so no user-model import workflow is supported.

## Acceptance gaps

- D7 is parked until Hull's own journal contains at least 50 eligible, scorable decision lineages. No mixed sources or generated labels. Core QA must verify provenance, select whole-session lineages chronologically, freeze the split and score; current data is insufficient and no accuracy result is claimed.
- Regrade the current Learned and manual Inbox answer states in light/dark, including long questions, keyboard selection, answer editing and digit typing. Specs: [Inbox](../../../../docs/design/screens/inbox.md#long-text-and-typing-slice-06-regrade), [Learned](../../../../docs/design/screens/learned.md#long-text-and-keyboard-slice-06-regrade).
- Complete independent review and DECISIONS.md acceptance proof. Per-source permission changes on an already-active source remain unsupported and deferred.

## Verified proof

- [x] #635 Implemented in PR #2264. Formatting, strict Clippy and tests passed. Shared-dev light/dark captures on November 8, 2026 (PR #2279) show the Learned empty state without its BookOpen illustration and with the existing copy intact. The scratch fixture had no Learned evidence, so compact ages and exact-time hover remain visually unverified.
- November 8, 2026: scratch-backed shared-dev Inbox regrade. Light and dark captures show the seeded open question and its `1` shortcut selecting option 1 without submission. Light captures show the manual editor accepting `1` and then `x`. The seeded question and options fit on one line, so wrapping stress and Learned answer/evidence states remain unverified. No answer or Learned evidence was created. Frames: `~/.jcode/scratch/hull-inbox-regrade-frames.QbwNdp/`.

## Next

1. Wait for ordinary Inbox use to produce sufficient authentic decisions, then run D7 under the approved rubric.
2. [ui.impl] Complete the visual regrade of the current Learned and manual Inbox answer states in light/dark. The current patch handles long belief list/detail text, correction prefill and selection, and top-aligned long choice labels; shared proof of the full keyboard/editing/digit paths remains.
3. Obtain independent review and close the SPEC proof only when all gaps have evidence.
