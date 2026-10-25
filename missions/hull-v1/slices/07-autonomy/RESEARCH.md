# Slice 07: Reuse and implementation gaps

Updated 2026-10-25 for Tayo's [simple autonomy contract](../../../../docs/architecture/autonomy.md). The previous six-class broker, exact-action approval and evaluated-policy unlock recommendations are superseded. They are not work to build next.

## Reuse what exists

Store already closes away intervals and projects a bounded, event-derived briefing with a stable high-water cursor. Runtime exposes presence and briefing facades. Keep those, the existing decision inbox, answer/continuation transaction, transcript and effect history. Do not build a second queue, briefing store or permission service.

The briefing must link to actual decisions and events so the user can see what happened and why. Answered, executed, failed, uncertain and waiting are distinct facts. A summary must not claim a tool ran merely because its answer was recorded.

## What changes the build

- One app-wide autonomy switch controls ordinary automatic answers. No second self-answer switch or evaluation unlock.
- Ordinary project and machine work, shell and configured MCP tools proceed without approval prompts. Keep existing project-root checks, run ownership, human takeover and recovery.
- Ask only for spending money, client-facing sends and irreversible harm outside the project. Apply that limit to the actual consequence, not an entire tool transport.
- Store records automatic answer, basis, event, receipt and continuation through the normal path. The transcript and return briefing show the result and anything still waiting.

Presence/briefing storage is not proof that these paths are complete. Follow [PROGRESS](PROGRESS.md) in the existing numeric slice order. This docs change adds no tests or gates and does not stop current implementation PRs.
