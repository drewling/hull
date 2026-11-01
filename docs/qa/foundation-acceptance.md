# Foundation acceptance record

This is a historical QA pointer, not a current test plan. Slice 03 status and acceptance judgments are recorded in its [SPEC](../../missions/hull-v1/slices/03-foundation/SPEC.md), [PROGRESS](../../missions/hull-v1/slices/03-foundation/PROGRESS.md), and [report](../reports/slice-03.md). Use `rig proof show` for the current proof state.

The earlier checklist and dated execution notes are superseded. Keep these distinctions when reading historical evidence:

- Fixtures and fake providers do not establish behavior against a real provider or external service.
- Recovery acceptance must guard against duplicate tool results and replay of completed external effects.
- Footprint measurements and their limitations live in [footprint-baseline.md](footprint-baseline.md); they do not establish an absolute memory budget or replace slice acceptance.

No historical result in this file overrides current GOAL, SPEC, PROGRESS, or the one-switch autonomy and credential-handling contracts.