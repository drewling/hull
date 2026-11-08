# Progress: User model

State: in progress. The user-model contract is in [docs/architecture/user-model.md](../../../../docs/architecture/user-model.md).

External import is out of scope. Learned has no import UI. The separate Runtime/Store file-import APIs and `ImportedAttributed` evidence-write path were removed, so no user-model import workflow is supported.

## Acceptance gaps

- D7 is parked until Hull's own journal contains at least 50 eligible, scorable decision lineages. No mixed sources or generated labels. Core QA must verify provenance, select whole-session lineages chronologically, freeze the split and score; current data is insufficient and no accuracy result is claimed.
- Regrade the current Learned and manual Inbox answer states in light/dark, including long questions, keyboard selection, answer editing and digit typing. Specs: [Inbox](../../../../docs/design/screens/inbox.md#long-text-and-typing-slice-06-regrade), [Learned](../../../../docs/design/screens/learned.md#long-text-and-keyboard-slice-06-regrade).
- Complete independent review and DECISIONS.md acceptance proof. Per-source permission changes on an already-active source remain unsupported and deferred.

## Next

1. [ui-impl] #635 Update Learned evidence rows to use the shared compact relative age and show the exact local date and time in the row tooltip. Belief rows already use `Theme::list_row` and shared `list_nav` stepping; evidence rows keep their current Tab stops and expand control. [Spec: Learned evidence rows](../../../../docs/design/screens/learned.md#empty-and-evidence-wording-slice-06-honesty-rule).
2. Wait for ordinary Inbox use to produce sufficient authentic decisions, then run D7 under the approved rubric.
3. [ui.impl] Complete the visual regrade of the current Learned and manual Inbox answer states in light/dark. The current patch handles long belief list/detail text, correction prefill and selection, and top-aligned long choice labels; shared proof of the full keyboard/editing/digit paths remains.
4. Obtain independent review and close the SPEC proof only when all gaps have evidence.
