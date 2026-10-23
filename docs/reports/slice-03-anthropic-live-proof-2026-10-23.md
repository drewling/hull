# Slice 03 Anthropic live generation proof snapshot

Plan item: 03-foundation/F7

**Status:** Supplemental pinned evidence for one advisor-run live Anthropic generation and tool-call proof. The advisor reports the run used `main` at `2eacd11d5d33b3abb273edc4b1658bf4b1cc5840`; QA has not independently verified the binary-to-source build linkage. It closes the known Slice 03 Anthropic-generation evidence gap for this path only. The advisor performed the live run; QA did not invoke the provider. The report is based on the advisor's run facts and redacted stdout. QA verified the supplied binary and output-file hashes locally.

No access tokens, authorization URLs, headers, private prompts, transcript contents, or credential values are included. No retained SQLite database was provided for independent QA inspection, so database state is not claimed as independently verified here.

## Run provenance

| Field | Evidence and source |
|---|---|
| Run attribution | **Supplied by advisor:** live Anthropic run by advisor-lead. |
| Source revision | **Supplied by advisor and resolved by QA:** `main` commit `2eacd11d5d33b3abb273edc4b1658bf4b1cc5840`. The reported association between this revision and the binary is advisor-supplied; the hashes establish artifact identity, not a cryptographic build link. |
| Binary | **Supplied by advisor; SHA-256 verified by QA:** `$HOME/.hull-proof/live_proof_231`, digest listed below. |
| Run time and exit | **Supplied by advisor:** `2026-10-23T00:10:45Z` to `2026-10-23T00:10:50Z`, exit code `0`. |
| Invocation | **Partially supplied:** binary and provider/model are identified; exact argument string was not included in the handoff. No command line is inferred. |
| Authentication | **Supplied by advisor and present in stdout:** `auth=reused_saved_hull_session`; no new consent flow was reported. |
| Verbatim success line | **Supplied stdout, SHA-256 verified by QA:** `provider=anthropic model=claude-sonnet-5-5 status=success stage=complete tool_result_ok=true`. |
| Host/toolchain | Not included in the supplied run metadata; not asserted. |

## Redacted result snapshot

The advisor-supplied stdout reports:

- Run ID `01a16618-8663-7652-b98b-7ab57e4f86ca`; evidence summary reports one attempt and one tool call.
- Attempt `01a16618-8663-7652-b98b-7ab6bf0e48e5` in `Completed` state on route `live-auth-proof-route`.
- Usage for Anthropic `claude-sonnet-5-5`: `ProviderReported`, 1,183 input and 211 output tokens, cache read/write 0/0, cost `4,476` USD micros, price catalog revision `hull-api-standard-global-2026-10-22-v2`.
- Tool call `01a16618-9332-7781-b70d-794963ce7635` with result `success`.

These are output-reported rows from the run's evidence summary, not a QA-side query of a retained SQLite file. The output says the example used `store.sqlite`, but a database artifact was not included in the available local evidence files.

## Earlier attempts and corrections

Two earlier redacted Anthropic attempts are included for an accurate history. The `2026-10-22T22:28Z` output failed at generation with `reason=protocol event_type=message_stop`; its SHA-256 is recorded below. A later `2026-10-22T23:34Z` output showed HTTP 200, `open_tool_blocks=1`, `stop_reason=max_tokens`, `stop_seen=true`, and `tool_result_ok=false`, consistent with the then-configured 128-token output cap; it did not complete the tool flow. The successful run above is a later advisor-reported run, not a relabeling of either failed attempt.

## Artifact hashes

SHA-256 digests were computed on the local binary and redacted output snapshots. The report does not include their contents beyond the safe lines and fields above.

| Artifact | SHA-256 |
|---|---|
| `$HOME/.hull-proof/live_proof_231` (advisor-supplied binary) | `9dfb07e085ac8f610751a4f51f8b92ba6c2cdba559959937a76b55e96e6a8603` |
| `$HOME/.hull-proof/claude-20261023T0011Z.txt` (successful run stdout) | `3df2ff589b155200e6208712405ab34882dda43df61bebd544abb5dc6c39b391` |
| `$HOME/.hull-proof/claude-20261022T2228Z.txt` (earlier `message_stop` failure) | `d7f41fa9229fe774699724c0e1df60b7124bd3000ce6a13eb8643da459051779` |
| `$HOME/.hull-proof/claude-20261022T2334Z.txt` (earlier `max_tokens` failure) | `d14cd8c1613ab9ccea0893e95240255bb0d22eec32037656d41b7a8f400f9f83` |

## Verification boundary

QA verified the exact safe stdout fields above and the listed artifact hashes. The run, authentication outcome, timing, and exit code are advisor-supplied. QA did not perform the live call, inspect credentials, independently query SQLite, or verify a retained database/replay. This evidence supports the observed Anthropic live generation and successful tool-call path only; it is not a claim of broader provider acceptance.
