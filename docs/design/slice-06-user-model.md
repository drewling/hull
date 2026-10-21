# Slice 06 user-model design brief

Date: 2026-10-21. Status: architect-transferred requirements draft, not an accepted visual design. Owner: design.designer, who finalizes M4 before M5. [Slice plan](../../missions/hull-v1/slices/06-user-model/PLAN.md) owns scope and behavior. [GOAL](../../GOAL.md) remains product authority. [PRODUCT](../../PRODUCT.md) and the accepted U2a brief govern visual authority. U2a governs until W4 is written and accepted. Reuse their tokens, do not invent values here. Record final native visual review in the slice's `proof/visual-review.md`.

## Surfaces and content

- What Hull understands is reachable through the existing command palette and inbox Why this answer, not a new top-level destination or personality quiz.
- Belief rows show a conditional statement, concise grounded reason, evidence/source count, visibility scope, last change, and Correct/Remove source. Distinguish direct user corrections from inferred beliefs.
- Import preview supports per-candidate adopt/reject and Adopt all remaining, with attributable source scope and partial progress. Rejected candidates do not silently return on retry.
- Separate Stop learning, Stop using model and Disable self-answer. Stop using disables model-based self-answer and invalidates pending suggestions. Explain the dependency. Paused learning may retain an explicitly usable previous model.
- Proposals show the answer, concise basis/evidence and evaluated confidence or abstention wording. M0 owns the evaluated band mapping. M4 finalizes a single small copy vocabulary, not arbitrary precision percentages. Confidence bands and Answered for you require text/glyph distinctions, never color alone (U2a C10). Use U2a `text_muted` for this informational metadata, not lifecycle `status_*` colors.
- Extend the existing answered/history view with Answered for you, an unreviewed count, Mark reviewed and Correct. Reviewed is not human endorsement, permission for an effect, or task acceptance.
- Removal confirmation enumerates active material removed and audits/backups retained under accepted policy. Do not promise deletion of source originals, external systems or unimplemented backup erasure.

## State checklist

The final brief must specify empty, insufficient and contradictory model states; import progress, partial failure, nothing found and encoding errors; source removal/rebuild pending; app-wide learning-paused status; stale proposal refreshed/invalidated; provider failure with usable manual answering; no evaluated confidence; pending and reviewed automatic answers; correction after an effect has already committed. Include cancellation and denied source access without leaking private contents in diagnostics.

## Reference board and limits

Mobbin MCP returned these exact IDs on 2026-10-21 and the images were visually inspected:

- [Personalization](https://mobbin.com/screens/fe169df1-f811-4c85-b28e-7dc0dad115e3): style/tone and characteristic dropdowns, custom instructions and About you. Reference for separating explicit edits and contextual information, not learned memory behavior.
- [Delete one saved memory](https://mobbin.com/screens/dd9efafc-19e8-4f22-a3da-f2b3b0ec7a71): the selected saved memory and consequence statement above distinct Cancel/Delete actions. Reference for scoped confirmation, not evidence of deletion propagation.

Designer extends the board only with inspected references. Static screenshots cannot prove behavior, accessibility or learning quality. No source images become app assets.

## M4 acceptance before app work

Designer records pass/fail criteria for accepted-token usage, contrast, visible keyboard focus, IME, VoiceOver labels/order, minimum window size, truncation and copy/select behavior, both themes, Reduce Motion and Increase Contrast. Apply the accepted brief's concrete thresholds rather than introducing new values in this draft. Review all states above and the source/control/receipt authority boundaries before M5. Native release screenshots and an actual keyboard walkthrough remain separate from the M6a owner-data evaluation and M6b public Runtime tests. No current native implementation or accessibility pass is claimed here.
