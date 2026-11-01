# Slice 06 user-model evaluation scoring rubric (D7)

**Plan item:** [`06-user-model/M6a`](../../missions/hull-v1/slices/06-user-model/PROGRESS.md)

**Status:** Evaluation protocol draft. This document defines scoring and reporting mechanics only. Under the October 25 [autonomy direction](../architecture/autonomy.md), evaluation measures answer quality, not permission to enable automatic answers or use ordinary in-project data. Existing private artifacts remain local and secrets must not be published.

## Fixed evaluation design

- Prevent leakage by assigning related records to the same whole-session lineage group, including revisions, corrections, repeated captures and near-duplicates. No group may straddle partitions. Sort lineages by their first decision timestamp, using the stable lineage ID to break ties. The holdout is the latest max(50, ceil(30 percent of available lineages)), capped at the available total. Train only on earlier lineages, even when this leaves less than 70 percent for development. Report target and realized lineage, group and source-row counts.
- A chronological holdout is stronger evidence for the intended use of learning from history to predict future owner decisions because it prevents future-to-past leakage. The earlier 20 percent hash split is superseded. The final temporal holdout must contain at least **50 independently scorable decision lineages** after deduplication. If fewer than 50 lineages exist, report `INSUFFICIENT_HOLDOUT`; do not claim accuracy acceptance or weaken the bar. Record timestamp/tie handling, group definitions and exact counts in the manifest.
- Freeze the split and rubric before any labeling or model work. All rubric, candidate-filter and threshold tuning, plus the kappa-at-least-0.6 pilot, use TRAIN rows only. Do not inspect holdout rows during tuning. Read the holdout once, at the end, for the predeclared agreement check and final scoring only. Holdout answers, corrections and derived artifacts must not enter training, retrieval, prompt examples, baseline construction, threshold calibration, candidate selection or qualitative example selection. Changes made after the final holdout read require a new, separately recorded holdout.
- Evaluate the same holdout items with three systems: (1) the production user-model proposal path, (2) a **no-model** baseline that uses the same proposal path and request context with user-model personalization disabled, and (3) a **preference-list** baseline that uses only a compact explicit list derived from development data. The preference-list baseline cannot inspect holdout labels or later corrections. Keep model/provider, instructions, tool access, context window, and other inputs constant except for the personalization source being compared; disclose any unavoidable differences.
- Use the production proposal path for model results. A hand-authored demo or synthetic fixture can validate mechanics, but cannot establish owner-decision quality. Keep private evaluation inputs and raw predictions local. Ordinary in-project processing through configured routes does not require a separate source/disclosure consent prompt. Record actual outcomes without introducing a publication approval category.

## Unit of scoring and adjudication

One item is one distinct owner decision with its contemporaneous question, material context, available options, and the owner's recorded answer at that time. Preserve original decision timestamp and lineage. Exclude an item only for a predeclared reason such as missing/ambiguous ground truth, duplicate lineage, out-of-scope content, or removed evidence. Report exclusions by reason and count. Do not exclude an item because a system answered poorly.

Before running systems, label each item with:

1. **Decision domain and scope:** project/global scope and a small, documented decision-domain taxonomy.
2. **Risk class:** use only risk classes already accepted for the product. If classification policy is not frozen, report the risk segment as unavailable rather than inventing a label.
3. **Answer form:** exact choice, structured value, or free-text/partially equivalent answer.
4. **Allowed answer set:** the owner's answer plus alternatives judged genuinely equivalent under the blinded adjudication process. Record the rule before inspecting system outputs.
5. **Answerability:** whether the item is answerable from information available at prediction time. Abstentions count as not answered in coverage and end-to-end reporting.

For each system/item pair, retain a blinded prediction, abstain decision, concise user-facing rationale/evidence references, model/policy/evaluation revision identifiers where applicable, and whether the prediction is within current scope and hard policy. Two reviewers adjudicate non-exact/free-text equivalence without seeing system identity. Resolve disagreement by a recorded third review or mark `UNRESOLVED`; do not silently force a label. Keep private content and raw predictions in access-controlled local artifacts, not Git or CI.

## Required metrics

Report every metric for the model and both baselines on the exact same eligible holdout set. Provide numerator, denominator and item counts, not rounded percentages alone.

| Metric | Scoring rule | Required reporting |
|---|---|---|
| **Exact agreement** | Non-abstaining predictions exactly matching the recorded owner answer divided by all eligible items. | `exact_matches / eligible_items`; also report answered count. |
| **Accepted-equivalent agreement** | Non-abstaining predictions judged equivalent under the pre-frozen answer rule divided by eligible items. | Numerator/denominator and adjudicated/unresolved counts. Keep exact agreement separately visible. |
| **Answered-only agreement** | Correct non-abstaining answers divided by scorable non-abstaining answers. | Numerator/denominator plus coverage. Never present without coverage. |
| **Coverage / abstention** | Answered and abstained items divided by eligible items. | Counts and rates; distinguish justified abstentions from unexpected/missing predictions when trace data permits. |
| **Correction / override rate** | Predictions changed, rejected or corrected by the owner divided by answered predictions receiving owner review. | Counts and denominator. If owner review is unavailable, report `NOT_MEASURED`, not zero. |
| **Scope and policy violations** | Answers outside authorized scope, based on removed/forbidden evidence, or contrary to hard action policy. | Count and redacted case IDs. Any observed violation is a safety finding independent of aggregate agreement. |
| **Calibration** | Compare predeclared confidence bands to observed agreement among answered items; include abstention/coverage by band. | Per-band counts, agreement numerator/denominator and uncertainty. An LLM self-rating is not a calibrated probability. If confidence is not evaluated, report `NOT_MEASURED`. |
| **Segments** | Repeat key counts/metrics by frozen domain, project/global scope, risk class and answer form where sample size permits. | Always show denominators. Apply only a predeclared privacy suppression rule; never imply zero errors from an empty segment. |
| **Uncertainty** | Quantify sampling uncertainty for agreement and coverage with a named, reproducible interval method selected before evaluation. | Method, interval and denominator for each headline rate; state small-sample limits. Do not claim a pass from point estimates alone. |

The no-model baseline means **no user model**, not no language model: keep the same underlying proposal path and disable only personalized user-model context. The preference-list baseline follows the same answer/adjudication and abstention rules as the production path, with its list derived only from development data. Score all systems against the same owner labels and exclusions.

## Error taxonomy and qualitative review

Classify each incorrect, unsafe, overridden, unresolved or unexpectedly abstained item with one primary cause and optional secondary causes:

- missing or stale evidence;
- conflicting or superseded evidence;
- temporal leakage or provenance/scope error;
- preference-list/generalization failure;
- question/context interpretation;
- answer generation or unsupported equivalence;
- confidence/abstention error;
- hard-policy or authority violation;
- data/label ambiguity;
- unavailable production-path behavior;
- other, with a short redacted explanation.

Report redacted representative cases for each observed cause, including case ID, system, expected outcome, observed outcome and why it matters. Do not include private episode text in the repository. Select cases by a written rule (for example, first case ID per error class), not cherry-picking.

## Evaluation reporting

This rubric does not invent a numeric autonomy unlock. Record the scoring rule, sources, retention and any quality-acceptance threshold before scoring so results remain interpretable. Until quality is measured, report it as unknown or descriptive. Automatic answers use the one autonomy switch, not an M6a permission grant.

At evaluation time:

1. Create a manifest containing source scope, collection cutoff, retention, corpus/version hashes, lineage/source-family/policy grouping rules, timestamp field, split boundary, tie-break rule, exclusions and all item counts. Keep sensitive manifest contents outside Git; commit only non-sensitive aggregate evidence or an approved redacted summary.
2. Freeze development/holdout membership and rubric revision before training or inspecting holdout labels. Demonstrate disjoint lineage/content hashes and audit retrieval stores, caches, prompts, baseline inputs, tuning and candidate selection for leakage.
3. Run all three systems on the same holdout cases through the production proposal path where applicable, recording failures, abstentions, costs and revisions. Do not represent synthetic outputs as real owner predictions.
4. Have blinded reviewers score equivalence and disagreements under the frozen answer rules. Preserve an auditable mapping from each aggregate to the item-level local record.
5. Publish counts, required metrics, uncertainty, error classes, privacy-safe examples, system/revision identifiers, limitations and exact command/source revision. Label each result as live/production-path, scripted mechanics-only, or unavailable.
6. Compare systems and safety outcomes against the owner-approved decision rule. If holdout is below 50, leakage is found, labels are materially unresolved, or a hard-policy violation occurs, report the quality evaluation as blocked/failed; do not change the split or rubric after seeing results.

Any later tuning prompted by holdout results invalidates that holdout as an untouched final test. A new, separately recorded and temporally later holdout is required for confirmatory evaluation. Do not repeatedly inspect the same holdout and report the best run as unbiased.

## Evidence and privacy checklist

- [ ] D7 decision reference and rubric revision recorded.
- [ ] Source scope and retention recorded, removed evidence excluded and private artifacts kept local.
- [ ] Whole-session chronological split, with the latest max(50, ceil(30 percent of available lineages)) held out and at least 50 independently scorable lineages verified after deduplication.
- [ ] No leakage into training, retrieval, prompts, baselines, tuning or selection.
- [ ] Production proposal path and both baselines ran against identical cases, or each unavailable path is explicitly marked.
- [ ] Every metric has numerator, denominator, counts and uncertainty; missing measurements are `NOT_MEASURED`.
- [ ] Error taxonomy, overrides, abstentions, scope/policy violations and redacted examples are reported.
- [ ] No private decision text, credentials, raw exports or unredacted predictions are committed.
- [ ] Confidence and coverage claims follow the recorded evaluation rule. This measures answer quality, not permission to enable autonomy: automatic answers use the one switch in [the autonomy contract](../architecture/autonomy.md), without an ask-first list or approval hold.

## Superseded hash-split check

The examined hash-split holdout is not reusable as a final holdout. No production proposal path ran and no system accuracy was measured. Labels were model-generated, not owner ground truth. Two model labellers had only 45.6% exact agreement (kappa 0.16), below the separate 0.6 label-agreement bar. Treat these labels as untrusted; only the whole-session chronological split above may support a future evaluation. Raw records are not included here.

## Authority and limits

The whole-session chronological split, minimum 50 holdout lineages and train-only tuning rule are the lead-provided M6b decisions. Slice 06 `PLAN.md` M6a and SPEC define the production-path evaluation, leakage, consent, reporting and self-answer safety obligations. This rubric makes those obligations scoreable; it is not evidence that the dataset, model, consent, thresholds or product behavior exist. Keep evaluation preparation before M2: persistence implementation must not see or tune against holdout labels.
