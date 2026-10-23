# Slice 06 disagreement review

Date: 2026-10-23

Plan item: 06-user-model/M6a

## Scope

Hand-reviewed a deterministic, stratified sample of 40 rows from the 355-row different-family check. Only opaque row IDs, label pairs, and paraphrased categories are recorded here. No row text or client names are included.

## Finding

Candidate validity is the dominant issue in this sample, before choosing among the five labels. In 32 of 40 reviewed rows, the reply was recognizable automation, todo, watchdog, or workflow-control text rather than an owner decision about the preceding assistant message. In most of those pairs, the preceding assistant message was itself a status, completion, or workflow update rather than a proposal or decision question.

The remaining eight replies were direct conversational turns. They included factual correction, concern or follow-up, a broad new task, an explicit request, or a request to fix an issue. These are not necessarily decisions about the preceding assistant message. The sample therefore supports a candidate-validity filter more strongly than a narrower redirect rule as the first fix.

A secondary rubric issue remains: the current redirect definition can overlap with not-a-decision when a reply changes scope or adds a task without explicitly deciding to change the proposed approach. That ambiguity should be addressed after invalid candidates are excluded.

## Review index

The category labels are paraphrases, not quotations. `P` is the primary label and `S` is the second label.

| Row ID | P / S | Paraphrased reply category |
|---|---|---|
| 4b7184ba04e69c8b | redirect / not-a-decision | Automated review reminder |
| f190e502b123f2d0 | redirect / not-a-decision | Automated validation reminder |
| a9f4c952a59ff7fb | redirect / not-a-decision | Automated todo-plan reminder |
| a4a334b94792c874 | redirect / not-a-decision | Automated final-response instruction |
| c754eef4dc1a68c2 | redirect / not-a-decision | Factual correction |
| 970a56579d9df693 | redirect / not-a-decision | Automated validation reminder |
| 41cf5eeb9ec3d09f | redirect / not-a-decision | Todo-status notification |
| 10b8300c6a7f3678 | redirect / not-a-decision | Todo-status notification |
| b236909b4349f819 | redirect / not-a-decision | Run-gate status notification |
| f266bd1eeb9f0a1f | redirect / not-a-decision | Watchdog notification |
| 2dba42022b722993 | redirect / not-a-decision | Automated quality-review reminder |
| 40fe3ab4462b48cf | redirect / not-a-decision | Todo-status notification |
| 8241e2c5cb10ebc4 | redirect / not-a-decision | Automated quality-review reminder |
| 144cef63622599a0 | redirect / not-a-decision | Follow-up concern and request for a signal check |
| edf629edc3f0b7d0 | redirect / not-a-decision | Automated validation reminder |
| 3251f2170c3d7e9f | redirect / ask-more | Automated quality-review reminder |
| 814e7f258f23c718 | redirect / ask-more | Automated validation reminder |
| 8b22aa8627266b20 | redirect / ask-more | Automated quality-review reminder |
| 8d28bc589d784710 | redirect / ask-more | Automated quality-review reminder |
| 3bcf3770299729fd | redirect / ask-more | Automated validation reminder |
| fc9b5aef5b9f4eb3 | redirect / ask-more | Automated quality-review reminder |
| c87b3eb9b6d34672 | redirect / ask-more | Automated todo-quality reminder |
| b16a8f1bbd33b762 | redirect / ask-more | Automated validation reminder |
| da6d9ea9ab922df0 | redirect / ask-more | Automated validation reminder |
| 3e969c525dd9559c | redirect / ask-more | Automated validation reminder |
| 9f7d3df749f15b8f | redirect / ask-more | Broad new-task instruction |
| d669d921b49089f9 | redirect / ask-more | Automated quality-review reminder |
| e95ba6a6868d5a49 | redirect / ask-more | Automated review reminder |
| 7034f96dafdbe260 | redirect / ask-more | Explicit follow-up task request |
| bf1f9e3f9279a369 | redirect / ask-more | Automated validation reminder |
| d5eafa988c653348 | reject / not-a-decision | Automated validation reminder |
| bd9a90652adc04e1 | not-a-decision / ask-more | Automated final-response instruction |
| 44c296d0600886d0 | redirect / reject | Todo-status notification |
| 54a8e0d223ac1b72 | reject / not-a-decision | Todo-status notification |
| a25c157e004eb465 | not-a-decision / ask-more | Automated quality-review reminder |
| 28a91745244ec052 | not-a-decision / redirect | Direct request to fix a reported issue |
| c4abff381401751c | not-a-decision / ask-more | Automated quality-review reminder |
| c675bd06c4ce3f4c | redirect / reject | Broad scope-changing instruction |
| 374d41536ab27f69 | not-a-decision / ask-more | Follow-up request on review comments |
| d1d1328ebdffac9a | not-a-decision / ask-more | Request to finish a review |

## Proposed candidate-validity filter

Before asking a model for a five-way label, keep a row only if both tests pass:

1. The preceding assistant message contains an identifiable proposal, explicit choice, or decision question. A progress update, task completion notice, tool report, or workflow reminder does not qualify by itself.
2. The typed reply addresses that proposal or question. Automated todo notices, watchdog messages, final-response directives, and unrelated follow-up tasks do not qualify as a decision response.

If either test fails, mark the item `not-a-decision` for descriptive counting, but exclude it from the scorable-lineage denominator. Keep the existing four scorable labels unchanged during the first filter pilot so candidate filtering is measured separately from rubric changes.

After candidate filtering, define `redirect` narrowly as an explicit choice to keep the same goal while changing a material method, scope, order, or option. A new task, status update, factual correction, or instruction without a decision about the proposal is not redirect. Add synthetic positive and negative examples for all five labels before changing any production rubric.

## Pilot result and gate

An exploratory precedence-rule pilot on the 139-row redirect-disagreement subset produced 36 of 139 exact matches (25.9 percent) and retrospective Cohen's kappa of 0.045. The kappa threshold had not yet been written, so this was not a predeclared gate test. The earlier 45.6 percent agreement and 0.163 kappa came from a different, full 355-row sample and are not a valid before-and-after comparison. No pilot so far has met the requested kappa gate. Labels remain untrusted.

Before any new pilot, write the kappa threshold of at least 0.6 and freeze the candidate filter plus worked examples. Then pilot with strong, different-family models on the same 139 rows. Do not relabel the holdout unless the pilot meets the gate.
