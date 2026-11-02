# User-model contract

Updated 2026-10-25 for Tayo's [one-switch autonomy direction](autonomy.md). This replaces the earlier M0 requirement for a separate self-answer switch, evaluation unlock and source/route approval gates. The Runtime implementation now uses configured routes without a separate source-disclosure approval while retaining user-set learning and model-use controls. Slice 06's measured-quality work remains in its existing order.

## Outcome

Keep a compact, replaceable understanding of the user's priorities, tradeoffs, risk posture, taste and communication. Learn from actual choices and corrections. Keep attributable episodes and counterevidence outside the active prompt. Rewrite the active model rather than appending instructions forever. Silence and an agent repeating its own suggestion are not user endorsements.

The model helps propose and make ordinary decisions. Its measured quality and uncertainty must be reported honestly, but they are not a second permission system. One app-wide autonomy switch controls ordinary automatic answers. There is no separate self-answer control, 95 percent unlock or per-scope evaluation approval. There is no ask-first list or consequence-based approval hold. Shell and MCP are ordinary tools. Project-root checks stay.

## Ownership

- Core owns the typed model, source, evidence, proposal and confidence values, with no SQL or provider dependencies.
- Store owns episodes, complete model replacements, proposal history, source removal, command receipts and event cursors. Provider calls do not run inside transactions.
- Runtime owns ingestion, bounded model jobs, request assembly, configured provider dispatch, usage accounting and restart-safe cleanup through the existing harness. Ordinary in-project data use does not require a separate disclosure/consent prompt.
- App reads and mutates through Runtime. It shows the model, sources, corrections, uncertainty and automatic-answer history. Import selection and preview are useful user controls, not a per-tool permission matrix.
- QA's existing evaluation measures real answer quality. Synthetic fixtures prove mechanics, not that Hull understands this owner. This contract does not create a separate quality-acceptance gate.

## Data and consistency

Use the existing typed IDs and project scope. Sources retain identity, content version, origin, status and timestamps. Episodes retain the actual author, source event, situation, choices/corrections and observable reasons. Beliefs retain conditions, supporting/counterevidence and honest uncertainty. Model revisions retain the evidence coverage and generation provenance needed to explain a result.

Keep record versions and compare-and-swap for complete replacement, source removal and concurrent updates. These prevent lost updates or resurrected deleted content, not approval checks for every action. Receipt replay returns the original committed outcome; changed input under the same command ID conflicts. Replaying a receipt never dispatches a second model job or continuation.

A complete replacement and its active pointer, evidence coverage, event and receipt commit together. Failed replacement leaves the previous valid model intact. Current Store source removal immediately excludes derived content, marks the source Removed, and purges its episodes and dependent retained revisions in the same transaction; it does not delete the original external file. See the journal-cursor section for the related cursor deletion and the retention-contract deviation. Stop learning and stop using remain model-content preferences, not additional autonomy switches. If the model is disabled or unavailable, ordinary project work remains available without it.

### Journal-backed manual-answer learning

This section carries the reviewed Slice 06 cursor contract from `c646adea`, reconciled with the current implementation below.

Slice 06 stores one `user_behavior_cursors` row per `(project_id, model_id, source_id)`. `checkpoint_cursor` and `enable_cursor` are exclusive project-journal boundaries. The row's `checkpoint_revision` fences competing page advances; `control_revision` is the concrete eligibility fence read by the worker and compared by the checkpoint CAS. Consumers resume from `max(checkpoint_cursor, enable_cursor)`. Project event cursors are globally monotonic, so a project-filtered `MAX(events.cursor)` is an exclusive boundary for that project's later events, but an unscoped maximum is not.

The schema upgrade initializes both cursors for each existing active project source at that project's committed event head. It does not change learning controls or create evidence. This is the no-backfill boundary: answers committed before migration are not learned. New source registration is a separate Store transaction that records the project head and creates the source and cursor before the answer to be learned is appended. A late registration starts at the then-current head and does not backfill an already committed answer. Registration failure must not undo or block the user's answer; that answer is not learned, and a later answer may retry registration.

Turning a model's learning control off stops evidence ingestion. Turning it back on advances each registered source cursor for that model to its project's then-current event head in the same Store transaction as the control change. Events committed while it was off are not backfilled. This model-wide control transition is implemented; changing learn permission on an already-active source remains unsupported, as noted below.

All `RuntimeCommand::AnswerDecision` submissions now pass through one Runtime orchestration path. For an eligible user-authored manual text choice, it attempts registration before submitting the answer, then drains one bounded journal page after commit. Preparation or drain failure is best effort and does not block the answer. The typed Runtime API reports whether learning was disabled, drained, unavailable, or not applicable; App shows an unavailable notice and CLI includes the status. Receipt replay reuses the same registration boundary and evidence identity, so it does not duplicate evidence.

Source removal is a soft status change, not a row deletion. The Store explicitly deletes the cursor in the same transaction as that status change, so foreign-key cascade is not relied on. Re-registration of a removed identity creates a fresh cursor at the current head; receipt replay does not reset an active cursor. Forgetting also purges source episodes and dependent retained model revisions in that transaction. This is existing privacy behavior and remains unchanged; the cursor work does not retain forgotten evidence.

Learn controls exist at different levels. A per-source learn-permission transition on an already-active source has no Store command; registration requires the existing active source to match, and reactivation uses a fresh cursor. Keep that source-permission transition unsupported and deferred. Separately, the model-level `LearningControls.learn_enabled` false-to-true transition is implemented: `set_learning_controls` advances each registered source's `enable_cursor` and `checkpoint_cursor` to the current event head for that source's project. Events committed while model learning is off are therefore not backfilled when it is re-enabled. The Store regression `source_registration_starts_at_head_and_reenable_moves_learning_floor` covers this boundary; do not conflate it with source-permission mutation.

Proposals retain request identity, answer value, model reference, concise basis, evidence links and actual run/attempt provenance. Do not display a model self-rating as calibrated confidence. A removed source cannot be presented as current evidence. Ordinary answers do not require policy/evaluation permission pins or repeated revision checks as an autonomy gate. Keep request consistency so an already resolved question cannot receive a second initial answer.

## One answer and continuation path

Manual and automatic answers share the existing decision-answer transaction. Automatic answers are visibly automatic (`Actor::System` with automatic origin), not impersonated user choices. Commit answer, event, receipt and continuation intent together. Preserve a user's actual correction rather than rewriting the executed history.

Runtime preserves current run ownership, human takeover, cancellation and uncertain-effect recovery. A held continuation does not silently flush on restart or handback. A committed answer is not proof that its continuation ran. No second queue, harness or permission service is needed. See [domain](domain.md) and [autonomy](autonomy.md).

## Evaluation is evidence, not authority

Keep the existing real-owner holdout and baseline work: earlier 70 percent for calibration, latest 30 percent for final holdout, with the existing 50-item proof target unchanged. Separate calibration from final holdout, exclude duplicate lineages and do not tune on answers still called held out. Report sample counts, errors, abstention/coverage, limits and usage honestly. A fictional fixture, a small selected sample or an LLM self-rating cannot establish owner accuracy.

An accepted evaluation report can justify a displayed measured score. It is not required to grant ordinary tool access or enable the one autonomy switch. The earlier 95 percent self-answer prerequisite and per-scope unlock are superseded by the October 25 product direction. No measured result is supplied by this document.

## Implementation status

Read slice 06 [PROGRESS](../../missions/hull-v1/slices/06-user-model/PROGRESS.md) for built behavior and remaining proof. Learning and model-use preferences control source content, not per-action consent. Resource bounds remain implementation facts, not duplicated numeric policy in this contract; removing this table changes no code or acceptance evidence.
