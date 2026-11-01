# Progress: Autonomy

State: in progress. The [one-switch autonomy contract](../../../../docs/architecture/autonomy.md) remains authoritative.

## Built

- Away/Present state, return-interval briefing, transcript/journal activity and bounded tool activity are Runtime-backed. Away does not add per-action approval prompts; project-root and scope checks remain.
- ResolveBlock can atomically answer an eligible decision during Away and continue work, with durable receipts, answer history and recovery.
- CLI presence and briefing commands expose the active Away interval or latest completed interval. The App offers a discoverable briefing reopen action and opens a project only for a confirmed project ID.
- Definitive pre-intent non-dispatch outcomes are recorded as `ToolCallNotDispatched` before returning. If persistence fails, surface that failure instead of claiming a durable rejection; successful dispatch remains on its normal path.

## Acceptance gaps

- Complete one recorded real-App Away-to-Present journey. Verify ordinary project, shell and configured MCP work continues without approval prompts while scope, owner and cancellation checks remain.
- Compare the return briefing and seat transcript with the journal: messages, decision basis, tool activity/results, actual usage, failures and held actions. Do not infer remote execution or invent missing details.
- Verify briefings open only on an actual Away-to-Present transition with recorded activity or waiting items; empty intervals do not interrupt. Mark only a successfully displayed snapshot seen. Retry failed loads without marking seen.
- Reopen the briefing without losing project, draft or navigation state. Verify review/undo only where available and record unavailable actions honestly.
- Complete current-running-app acceptance and UI quality review. CLI and Runtime tests do not prove the App journey.

## Next

Complete the real-App journey against the existing journal and transcript, then review the visible tool-activity and briefing states before slice acceptance.
