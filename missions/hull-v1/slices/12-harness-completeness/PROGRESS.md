# Slice 12 progress

## Current state

Saved seat plans, lead reads, seat and project views, the open-todos nudge, shell and background task handling, and shared app/CLI tool registration are implemented. Invalid active-item counts now tell the model the exact `in_progress` rule and observed count. Existing evidence includes a fake-provider app flow and a real-model CLI flow; it does not establish a live-model app flow. See [SPEC](SPEC.md) for the capability and proof contract.

## Next and acceptance gaps

- Keep the saved Store plan authoritative across compaction and restart. Re-read it into continuation context, handle read failures honestly, and prove actual compaction and restart rather than only history replacement. Do not let summaries override the saved plan or replay duplicate work.
- Verify native keyboard access to saved-plan views and the shared app/CLI flow, including configured MCP success and failure. Do not claim fake-provider app evidence as live-model app proof.
- Preserve cancellation, human control, ownership and configured stops during nudges. Shell restart must not replay an uncertain process or report it as successful.

Hooks, skills, slash commands and web search remain in V2; routine creation remains in slice 10.
