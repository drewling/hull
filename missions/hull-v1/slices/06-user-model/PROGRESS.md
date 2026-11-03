# Progress: User model

State: in progress. The user-model contract is in [docs/architecture/user-model.md](../../../../docs/architecture/user-model.md).

## Built

- The Learned destination is app-wide in the sidebar while its records remain project-scoped; without an active project, the entry explains why it is unavailable.
- Learned can load evidence beyond the first page. Continuation stays bound to the same model and project; stale results are ignored, failed loads can retry, and the control disappears when the list is exhausted.
- Versioned, project-scoped learning sources, episodes, revisions, permission state and decision lineage.
- Fixed-high-water journal reads reject boundaries beyond the project's committed head, preventing learned cursors from advancing into future event positions.
- Learning failure does not block the user's answer.
- Read-only local import preview supports text, Markdown and versioned JSONL. Structured decisions are explicit opt-in, start unselected, and are rechecked before atomic adoption; plain text remains preview-only.
- Selections above Runtime's five-file preview window retain their original paths and can be reviewed and adopted across pages. Revisited pages are re-previewed before selections remain active, and Runtime rechecks every selected source before one atomic Store commit. Runtime atomicity/source-recheck and GPUI page-retention regressions pass.
- Re-enabling model-level Learn advances registered source cursors to the current project journal head, so events committed while Learn was off are not backfilled. Per-source permission changes on an active source remain unsupported.
- Forgetting removes source episodes and dependent retained revisions while marking the source removed. User-authored adoption remains distinct from imported attribution.
- Grounded proposals flow to the existing Inbox for review. Provider output cannot answer or approve on the user's behalf; manual answer remains available.
- M6a mechanics validation now requires the frozen RFC 3339 holdout boundary explicitly and checks supplied rows against it. The local holdout reader is opt-in after split freeze. Synthetic tests cover the boundary only; this harness does not select the chronological split or score D7.
- PR #1099 gives Learned save and error messages a status role. The announcement is source-verified, not heard in VoiceOver.

## Acceptance gaps

- D7 is parked until Hull's own journal contains at least 50 eligible, scorable decision lineages. No mixed sources or generated labels. Core QA must verify provenance, select whole-session lineages chronologically, freeze the split and score; current data is insufficient and no accuracy result is claimed.
- Complete the signed CLI real-model proposal smoke from an approved build. Existing rewrite evidence does not prove proposal generation.
- Regrade import and proposal Inbox states in light/dark, including long proposals, keyboard selection, answer editing and digit typing.
- Complete independent review and DECISIONS.md acceptance proof. Per-source permission changes on an already-active source remain unsupported and deferred.

## Next

1. Wait for ordinary Inbox use to produce sufficient authentic decisions, then run D7 under the approved rubric.
2. Complete visual regrade and the signed CLI proposal smoke.
3. Obtain independent review and close the SPEC proof only when all gaps have evidence.
