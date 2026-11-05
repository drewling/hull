# Slice 12 progress

## Current state

Saved seat plans, lead reads, seat and project views, the open-todos nudge, shell and background task handling, and shared app/CLI tool registration are implemented. Invalid active-item counts now tell the model the exact `in_progress` rule and observed count. Existing evidence includes a fake-provider app flow and a real-model CLI flow; it does not establish a live-model app flow. See [SPEC](SPEC.md) for the capability and proof contract.

Transcript tool-result safety follow-up (5 Nov 2026): ordinary Success and Unknown details are URL-redacted and capped at 1,200 characters plus an ellipsis. `ordinary_tool_result_details_redact_urls_and_bound_success_output` and `ordinary_unknown_tool_result_details_redact_urls_and_bound_output` cover secret-bearing URLs and long output. `cargo test -p hull-app --bin hull-app transcript::tests::` passed (35 tests).

Inbox-question detail finding (5 Nov 2026): Runtime `ask_user` returns only a decision ID and `recorded` outcome, but the transcript detector accepts any successful JSON with those fields and displays all fields. A matching external tool result can therefore carry untrusted, long details. The question summary and decision ID remain intact; the same 1,200-character cap now applies after URL redaction. `inbox_question_details_keep_summary_and_bound_long_payload` covers the display cap and redaction; all 36 transcript tests passed.

## Next and acceptance gaps

- Keep the saved Store plan authoritative across compaction and restart. Re-read it into continuation context, handle read failures honestly, and prove actual compaction and restart rather than only history replacement. Do not let summaries override the saved plan or replay duplicate work.
- Verify native keyboard access to saved-plan views and the shared app/CLI flow, including configured MCP success and failure. Do not claim fake-provider app evidence as live-model app proof.
- Preserve cancellation, human control, ownership and configured stops during nudges. Shell restart must not replay an uncertain process or report it as successful.

Hooks, skills, slash commands and web search remain in V2; routine creation remains in slice 10.

CLI real-model run (4 Nov 2026, staging after #1480, `hull` built 19:53 CST, Haiku low, scratch store `smk73`): a seat saved a 3-item plan (revision 1), `/compact` wrote a manual-compaction usage row, and a later separate `hull` process read the plan back with no hints and moved alpha-step to completed and beta-step to in_progress (revision 2, three items, one in_progress, no duplicates). The box stays open: the App path, the lead seeing the same progress, and automatic compaction were not run. Minor: the first save attempt returned invalid_arguments ("Replacing a todo plan requires its revision and items") and the model recovered by reading first.
