---
id: OPR.99.0.18
mission: hull-v2
stage: planned
created: 2026-10-24
intent: "Extend Hull with reusable workflows, web research, agent-run teams and one same-store operator."
depends_on: ["OPR.99.0.17"]
---

# Mission: Hull v2

## What this is

A team can reuse the user's workflow files, run automation at known lifecycle points, research with traceable sources and manage itself through existing Runtime commands. The one operator uses the app Runtime for staffing, repair and app restart through the existing lifecycle. Only one host opens the Store at a time; the headless CLI uses it when the app is closed. The authoritative requirements and primary references are in [GOAL-V2.md](../../GOAL-V2.md), with Slice 05 Decision C resolving the alpha host model. New slices are planned work, not implementation or acceptance evidence.

V1 retains its own unfinished tools, todos, Schedule mode, acceptance and polish. This mission does not inherit permission to mark them complete. The preserved slice10-contract branch was merged as input, keeping current V1 files unchanged and avoiding duplicate turn-cap or mode-layer work.

## Ordered slices

| Order | Slice | Observable outcome |
| --- | --- | --- |
| 01 | [Skills and commands](slices/01-skills-and-commands/SPEC.md) | A seat loads a skill on demand and the user runs a named command with visible source and expansion. |
| 02 | [Hooks](slices/02-hooks/SPEC.md) | Authored lifecycle automation runs once at the right event, with honest pre-action veto and post-action feedback. |
| 03 | [Web search](slices/03-web-search/SPEC.md) | A seat searches, reads and cites pages, with explicit fallback and failures. |
| 03b | [Model change at turn end](slices/03b-model-change/SPEC.md) | The existing picker queues a provider/model change without interrupting the admitted turn. |
| 04 | [Agent-run team](slices/04-agent-run-team/SPEC.md) | The lead manages prompts, team structure and owned work, with live reversible changes and no seat-count or seat spend cap. |
| 05 | [The operator](slices/05-operator/SPEC.md) | One operator staffs and repairs the team and restarts the app through the existing lifecycle, with one Store host at a time. |
| 06 | [Remove work-blocking limits](slices/06-remove-work-blocking-limits/SPEC.md) | Large and long-running work continues without arbitrary ceilings or silent omissions, retaining disclosed resource/protocol bounds. |
| 07 | [Repository and team friction](slices/07-repository-and-team-friction/SPEC.md) | Fix evidenced discoverability, guidance and coordination friction without disrupting active work. |

Follow [V1's current priorities](../hull-v1/PROGRESS.md#now) and [V2's current state](PROGRESS.md#current-state) for the work order and authorized nonoverlapping work. This is queued implementation, not a spec-only end state. Each slice's PROGRESS lists its next steps; mission YAML leaves slices inactive until implementation is assigned. Use the same SOP and whole-capability PR sizes.

## Requirements shared by every slice

1. App and CLI use the same underlying Runtime behavior and durable transcript. A restart does not silently replace loaded instructions, duplicate an effect or forget the reason work stopped.
2. The user can see the selected source/configuration, what happened, what failed and what to do next. Invalid files, unavailable tools and empty discovery have designed states and a keyboard path where interactive.
3. Keep the one autonomy switch, no consequence-based approval holds, project-root checks and existing cancellation/control checks and any turn limit explicitly configured through the headless CLI. No imported skill, hook result or fetched page can grant authority. No hook reapproval system or second queue.
4. Acceptance is demonstrated through the real app and CLI. Existing behavior tests and evidence are reused, with tiny real cheap-model calls for model paths under AGENTS.md. One reviewer and the normal designer pass for UI work apply, not a new testing or approval process.

## Not included

A second agent engine, general plugins, browser automation, mandatory service integrations and remote/mobile access. Additional composer modes need a concrete job before being scoped. No implementation, runtime checks, screenshots or acceptance outcomes are claimed by this docs PR.

## Done means

The seven product slice proof contracts, 01 through 06 including 03b, are evidenced and accepted in order, with no acceptance gaps concealed as completed work. Slice 07 fixes concrete friction without a separate proof gate. The [documentation checklist](PROGRESS.md#documentation-pass) is updated against shipped behavior and current screenshots after polish, not filled from this planned spec.
