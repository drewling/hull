# Omnigel bundle: concepts for Hull

Date: 2026-10-23. Author: design.researcher. Status: reference only. Nothing here is ported, copied, or made a runtime dependency.

## What was read

Bundle: `~/Downloads/omnigel-bundle-20261022/`, four packages. It replaces the stale `omnigel-sharing-bundle-0.1.0`.

| Package | Version | Read |
| --- | --- | --- |
| Crews | 0.2.5 | `skills/crews/SKILL.md`, file list of `references/` |
| Instant-SME | 2.0.3 | `skills/instructions/SKILL.md` (the coordinator workflow only) |
| Iterative Plan Improvement | 0.1.2 | `skills/iterative-plan-improvement/SKILL.md`, `provenance.json` |
| Omnigel | 0.1.3 | `skills/omnigel/SKILL.md`, file list of `references/` |

Not read in depth: the individual reference files, the formation prompt, and the Python and SQLite helpers. Nothing was run.

Checks on the bundle:

- Each of the four good `.zip` files lists the expected package tree. The four copies in `.failed/` are 38-byte "requested file could not be found" placeholders and were ignored.
- No package has a LICENSE or NOTICE file, and no `plugin.json` has a licence field.
- `iterative-plan-improvement` ships `docs/provenance.json`, which says "No new open-source license is inferred by this packaging pass."
- Hull's `docs/PROVENANCE.md` lists this bundle as "No licence granted. Concepts only. No code ported."

Version change from 0.1.0: Instant-SME is now a single owner plugin, `instant-sme:instructions`. The standalone `instant-sme` skill is an alias. The formation prompt lives in the package and is not reproduced here.

## Mapping

GOAL.md names Instant-SME for agent and seat generation, Crews for coordination, and Omnigel for learning. Iterative Plan Improvement is added for the planning flow.

### 1. Instant-SME to Hull seat generation

Patterns in the package:

- Each new expert starts with no inherited history, so the expert does not carry old context into a new role.
- Formation has fixed steps: the role is chosen before creation, the expert acknowledges, the expert gets its role, and it reports readiness only after it writes its own dossier in chat.
- The caller keeps the agent handle, the formation evidence and the dependency version. Later work goes to the same handle.
- A ready-made dossier is never handed to an expert. If one appears, that expert is replaced, not repaired.

Hull idea: when a seat gets a new occupant, record a formation receipt with the seat id, the generation number, and the version of the formation rules used. Work goes to the same seat after readiness. This fits OpenRig's model, where the seat is durable and the occupant can change.

Open question for the architect: which slice owns seat generation. The mapping above assumes it sits with the seat lifecycle, not with the user model.

### 2. Crews to coordination (slices 05 and 07)

Patterns in the package:

- Before dispatch, each crew gets a role and authority map: the reporting lead, the decision owner, the priority adviser for each domain, and the rule for how a lead may override advice.
- Each work item has one owner and one set of writable paths. Conflicting code edits use separate workspaces or run in series.
- Consequential work gets an independent check when practical.
- A report about the work does not count as the work. Leads read the artifact itself.
- The coordinator asks only for information that changes authority or the result, and keeps independent work moving while it waits.

Hull ideas:

- Slice 05: one owner and writable paths per work item, plus a review step that reads the artifact, not the report about it.
- Slice 07: the rule that the coordinator asks only when the answer changes authority matches the never-list idea. Keep the list of what the lead may not answer for the user as the single source.

### 3. Omnigel to learning (slice 06)

Patterns in the package:

- An operating cycle with discover, design, run, measure, and optimize steps.
- Measurement decides on observed results, costs and uncertainty, and includes a rollback path for any change.
- Recovery attributes a failure to a cause before it routes remediation.
- An explicit halt overrides queued work and schedules.
- Every observation, proposal and decision is recorded with its receipt.

Hull ideas for slice 06:

- Proposals carry the evidence they rest on and a rollback path.
- A halt from the user stops queued learning work at once.
- Attribute a bad outcome to a cause before changing the model.

These are ideas only. The user model and its schema belong to the architect's documents, and this report does not edit them.

### 4. Iterative Plan Improvement to the Hull planning flow

Patterns in the package:

- The plan, the success contract and the review inputs are frozen as immutable versions before review.
- Each new review goes to a fresh reviewer, kept apart from earlier scores and from the reviewers who gave them.
- For each piece of advice, the caller records its decision and the reason for it, including deferral.
- The loop ends once the threshold is met, the run is paused, a limit is hit, or the work proves infeasible. The reviewed version is what gets handed back.

Hull ideas: Hull already uses an independent reviewer seat for code. The new parts are freezing the plan as a versioned input and hiding prior scores from the next reviewer. Apply these to slice PLAN.md changes that need review.

## Do not port

- Probability thresholds. Without calibration, a stated probability is an opinion dressed as a number. Hull should not treat it as evidence.
- The Codex plugin manifests, the skill loader, and the separate-agent tool calls. These are host-specific.
- The Python helpers and the SQLite control kernel. Hull keeps engine and tool dependencies small and pure Rust where it can.
- Any prompt text. The formation prompt and the reference wording are not copied.

## Proposed PROVENANCE row

For the architect or main-lead to add. This report does not edit `docs/PROVENANCE.md`.

| Source | Licence | Use |
| --- | --- | --- |
| Omnigel bundle 2026-10-22 (Crews 0.2.5, Instant-SME 2.0.3, Iterative Plan Improvement 0.1.2, Omnigel 0.1.3) | No licence granted | Concepts only. Mapping in `docs/reports/omnigel-concepts.md`. No code or prompt text ported. |

The existing row names the 0.1.0 bundle. It can be replaced with this one.

## Next steps

1. Main-lead or the architect confirms the owning slice for seat generation.
2. Main-lead or the architect adds the PROVENANCE row above.
3. If a pattern is later ported, write it in Hull's own words and add the source and SHA to PROVENANCE at that time.
