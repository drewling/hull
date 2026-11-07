# Progress: Autonomy

State: in progress. The [one-switch autonomy contract](../../../../docs/architecture/autonomy.md) remains authoritative.

## Acceptance gaps

- Complete one recorded real-App Away-to-Present journey. Verify ordinary project, shell and configured MCP work continues without approval prompts while scope, owner and cancellation checks remain.
- Compare the return briefing and seat transcript with the journal: messages, decision basis, tool activity/results, actual usage, failures and held actions. Do not infer remote execution or invent missing details.
- Verify briefings open only on an actual Away-to-Present transition with recorded activity or waiting items; empty intervals do not interrupt. Mark only a successfully displayed snapshot seen. Retry failed loads without marking seen.
- Reopen the briefing without losing project, draft or navigation state. Verify review/undo only where available and record unavailable actions honestly.
- Complete current-running-app acceptance and UI quality review. CLI and Runtime tests do not prove the App journey.

## Bounded running-app observation (7 Nov 2026)

In a clean scratch project, switched Away on at 17:08 UTC and submitted a small greeting-file task while still interacting with the app. Haiku 5.5 through OpenRouter wrote and read `greeting.txt` without an approval prompt, then reported the chosen text and its rationale. The file contained `Hello, and welcome! Glad you're here.` On returning at 17:10 UTC, the native briefing showed one completed task with the submitted task as its reason. This is consistent with the completed task, but the briefing did not display the chosen greeting or its rationale in the visible row.

This short, actively observed exercise is not the required real away period. It did not exercise the automatic answer to a blocked decision, shell or configured MCP work, all consequence categories, or a full journal and usage comparison. The acceptance box stays open.

### Unattended scheduled work

A one-off routine was created before Away, then the scratch app was left unattended from 17:15 to 17:19 UTC. The stored occurrence started at 17:18:03 and completed at 17:18:09. Its Haiku 5.5 transcript records two successful shell calls writing and verifying `away-note.txt`; the file contained `Hello from the project! Greetings and welcome.` The return briefing listed `Write away-note.txt greeting` as completed with one evidence item, consistent with the occurrence and file. The assistant did not explain the wording despite the request. Provider-reported usage was 35,408 input and 674 output tokens, with no cost reported; the visible briefing did not include that usage or shell details.

### Briefing reopen and empty return

On 7 Nov at 17:39 UTC, restarted the shared dev app with the same scratch data. It did not automatically open the previous briefing. The Briefing control reopened the 17:15 to 17:19 interval and its completed `away-note.txt` row. After Done, switched Away on at 17:40:07 and off at 17:40:19 without starting work. The app stayed on the prior destination rather than opening a briefing. Explicitly opening Briefing showed the new interval and “Nothing to show from your time away.” The shared binary had been rebuilt at 17:36 UTC; its exact source SHA was not established. This did not test draft preservation, failed reads or concurrent activity.

This proves one unattended scheduled shell task and its high-level briefing, not the entire acceptance contract. There was no blocked decision to self-answer and no configured MCP operation or broad consequence-category exercise. The box remains open.

## Next

Complete the real-App journey against the existing journal and transcript, then review the visible tool-activity and briefing states before slice acceptance.

## Spec sections for UI proof (design-designer, 6 Nov 2026)

- Return briefing and transcript match: `docs/design/screens/away.md` "Row", "States". Tool activity rows: `docs/design/screens/seat-view.md` "Tool rows and hooks".
