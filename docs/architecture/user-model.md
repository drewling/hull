# User-model contract

Updated 2026-10-25 for Tayo's [one-switch autonomy direction](autonomy.md). This replaces the earlier M0 requirement for a separate self-answer switch, evaluation unlock and source/route approval gates. The Runtime implementation now uses configured routes without a separate source-disclosure approval while retaining user-set learning and model-use controls. Slice 06's measured-quality work remains in its existing order.

## Outcome

Keep a compact, replaceable understanding of the user's priorities, tradeoffs, risk posture, taste and communication. Learn from actual choices and corrections. Keep attributable episodes and counterevidence outside the active prompt. Rewrite the active model rather than appending instructions forever. Silence and an agent repeating its own suggestion are not user endorsements.

The model helps propose and make ordinary decisions. Its measured quality and uncertainty must be reported honestly, but they are not a second permission system. One app-wide autonomy switch controls ordinary automatic answers. There is no separate self-answer control, 95 percent unlock or per-scope evaluation approval. Only spending money, client-facing sends and irreversible harm outside the project require asking the user. Shell and MCP are ordinary tools. Project-root checks stay.

## Ownership

- Core owns the typed model, source, evidence, proposal and confidence values, with no SQL or provider dependencies.
- Store owns episodes, complete model replacements, proposal history, source removal, command receipts and event cursors. Provider calls do not run inside transactions.
- Runtime owns ingestion, bounded model jobs, request assembly, configured provider dispatch, usage accounting and restart-safe cleanup through the existing harness. Ordinary in-project data use does not require a separate disclosure/consent prompt.
- App reads and mutates through Runtime. It shows the model, sources, corrections, uncertainty and automatic-answer history. Import selection and preview are useful user controls, not a per-tool permission matrix.
- QA's existing evaluation measures real answer quality. Synthetic fixtures prove mechanics, not that Hull understands this owner. No new tests or gates are introduced here.

## Data and consistency

Use the existing typed IDs and project scope. Sources retain identity, content version, origin, status and timestamps. Episodes retain the actual author, source event, situation, choices/corrections and observable reasons. Beliefs retain conditions, supporting/counterevidence and honest uncertainty. Model revisions retain the evidence coverage and generation provenance needed to explain a result.

Keep record versions and compare-and-swap for complete replacement, source removal and concurrent updates. These prevent lost updates or resurrected deleted content, not approval checks for every action. Receipt replay returns the original committed outcome; changed input under the same command ID conflicts. Replaying a receipt never dispatches a second model job or continuation.

A complete replacement and its active pointer, evidence coverage, event and receipt commit together. Failed replacement leaves the previous valid model intact. Removing a source immediately excludes its derived content and schedules restart-safe cleanup without deleting the original external file. Stop learning and stop using remain model-content preferences, not additional autonomy switches. If the model is disabled or unavailable, ordinary project work remains available without it.

Proposals retain request identity, answer value, model reference, concise basis, evidence links and actual run/attempt provenance. Do not display a model self-rating as calibrated confidence. A removed source cannot be presented as current evidence. Ordinary answers do not require policy/evaluation permission pins or repeated revision checks as an autonomy gate. Keep request consistency so an already resolved question cannot receive a second initial answer.

## One answer and continuation path

Manual and automatic answers share the existing decision-answer transaction. Automatic answers are visibly automatic (`Actor::System` with automatic origin), not impersonated user choices. Commit answer, event, receipt and continuation intent together. Preserve a user's actual correction rather than rewriting the executed history.

Runtime preserves current run ownership, human takeover, cancellation and uncertain-effect recovery. A held continuation does not silently flush on restart or handback. A committed answer is not proof that its continuation ran. No second queue, harness or permission service is needed. See [domain](domain.md) and [autonomy](autonomy.md).

## Existing engineering bounds

These are model/storage/resource bounds, not approval rules for ordinary work. This doc change does not change their code or claim their acceptance.

| Area | Existing direction |
|---|---|
| Active model | At most 16 KiB canonical JSON and 64 beliefs. Validate complete replacements, do not silently trim governing instructions. |
| Provider request | Count or conservatively estimate the complete request, including instructions, schemas, excerpts and framing. Show actual route usage and do not invent tokenizer precision. |
| Refinement | One in-flight replacement per scope; bounded batches of at most 128 episodes and 64 KiB excerpts. Expose pending coverage rather than silently claiming it was processed. |
| Imports | Selected UTF-8 text, Markdown and versioned JSONL; 2 MiB per file, 10 MiB per batch, at most 1000 candidates. Show parse/size failures. Selection must not silently adopt rejected candidates. |
| Retention | Active plus one previous derived revision; at most 5000 source episodes per scope and 180 days, with restart-safe removal. No secure-erasure or backup-deletion promise. |

## Evaluation is evidence, not authority

Keep the existing real-owner holdout and baseline work: earlier 70 percent for calibration, latest 30 percent for final holdout, with the existing 50-item proof target unchanged. Separate calibration from final holdout, exclude duplicate lineages and do not tune on answers still called held out. Report sample counts, errors, abstention/coverage, limits and usage honestly. A fictional fixture, a small selected sample or an LLM self-rating cannot establish owner accuracy.

An accepted evaluation report can justify a displayed measured score. It is not required to grant ordinary tool access or enable the one autonomy switch. The earlier 95 percent self-answer prerequisite and per-scope unlock are superseded by the October 25 product direction. No measured result is supplied by this document.

## Implementation status

Read slice 06 [PROGRESS](../../missions/hull-v1/slices/06-user-model/PROGRESS.md) for built behavior and remaining proof. Current code still contains older disclosure/source-permission checks and manual-only answer paths. Those are follow-up code changes, not removed by editing this contract. Do not stop current PRs or tick acceptance boxes on the strength of this documentation.
