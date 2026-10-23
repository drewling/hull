# Slice 06 disagreement review, preliminary

Date: 2026-10-23

## Scope and limitation

A deterministic, stratified sample of 40 disagreement rows was prepared for private review. The local accessibility view exposed 19 complete rows and part of a twentieth, not all 40. The review stopped there to avoid further exposing private record text through tool output. This is a preliminary signal, not a completed 40-row audit. No row text, record IDs, names, or paths are included here.

## Finding

The clearest recurring issue is candidate validity, not merely a vague meaning of “redirect.” In the visible sample, many pairs were status updates, task-completion notices, tool or harness reminders, todo prompts, or workflow constraints rather than a decision about an assistant proposal. The extractor's rule that any typed turn following an assistant message is a candidate does not establish that the preceding assistant message proposed a decision or that the reply decided it.

This creates several apparent label conflicts:

- A procedural reply can look like a “redirect” if the classifier treats any new instruction or next step as changing the proposal.
- The same reply can be “not-a-decision” when the classifier recognizes that no decision was made.
- A reminder, warning, or status prompt can look like “ask-more” to one classifier even when it does not ask the owner for information.

There are also genuine boundary cases between redirect and not-a-decision when one reply mixes acceptance, a changed approach, and unrelated follow-up instructions. The visible sample does not justify making that boundary the primary explanation for the disagreement.

## Recommendation before the next pilot

1. Tighten candidate eligibility: require an identifiable assistant proposal, choice, or explicit decision question, not just an immediately preceding assistant message.
2. Add an explicit “no decision on the proposal” test before assigning any of the four scorable classes.
3. Define redirect narrowly as an explicit decision to pursue the same goal by a materially different method, scope, order, or option. A new task or status update alone is not redirect.
4. Include worked positive and negative examples for all five labels, including mixed replies and automation/status text.
5. Preserve this 139-row pilot set, but report its candidate-quality limitations. Recheck the candidate filter on a blinded sample before relabelling the full holdout.

The revised-rule pilot on the 139-row redirect-disagreement subset produced 25.9 percent exact agreement. The earlier 45.6 percent was measured on a different, full 355-row sample, so these values are not a valid before-and-after comparison. The revised-rule result is below the requested kappa gate and is not evidence that labels are reliable. No label is marked trusted.

## Process note

The private review file was mode 0600 inside the restricted proof directory. The local accessibility response nevertheless included record text in tool output. Review stopped immediately. This report contains only aggregate observations. Do not reuse or redistribute that tool output. Any further manual review needs a method that keeps record text out of tool transcripts.

## Decision status

No further rubric pilot or full-holdout relabelling has been run. The next step is to complete the requested private review safely, then draft worked examples and freeze the kappa threshold before any new pilot calls.
