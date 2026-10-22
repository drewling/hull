# Slice 03 Item 1 evidence

Plan item: 03-foundation/F3b

**Status:** OpenAI live proof passed according to the advisor-provided run record. The live and scripted evidence below are distinct. The OpenAI result answers the Hull-credential question raised by `live-proof-retraction.md`; this report supersedes that retraction only for the question of whether a Hull-owned OpenAI sign-in has succeeded. The retraction remains accurate for the earlier Jcode-credential run and is not itself edited.

No access tokens, authorization URLs, request headers, or credential values are included here.

## Live OpenAI run

All fields in this section are **supplied by the advisor's live-run artifacts** unless explicitly marked as source-inspected. QA read the redacted output and metadata files, but did not inspect a retained SQLite database. The example deleted its temporary database on exit.

| Required field | Evidence |
|---|---|
| Hull source | `c687aefeb9835c935c42867c80e93f9cf4a178b4` (`main`). Advisor metadata reports a clean checkout and zero tracked changes. |
| Rust/tool host | `rustc 1.99.1 (58cf8f9c3 2026-10-13)`; `Darwin 27.2.0 arm64`. |
| Command | Built once with `cargo build --locked -p hull-runtime --example live_proof`, copied to `~/.hull-proof/live_proof`, then invoked as `~/.hull-proof/live_proof --provider openai`. The recorded invocation did not specify `--model`, `--evidence-dir`, or `--fallback-proof`; the model defaulted to `gpt-6.1-sol`. |
| UTC timing | Metadata: started about `2026-10-22T17:06:10Z`; Tayo completed browser consent at `17:09Z` and the loopback callback arrived; process exited before `17:09:28Z`. The advisor's result message was sent during 17:09-17:11Z. Times are approximate where marked. |
| Exit | Advisor reports PASS and metadata says normal exit after the final rows with no failure line. A numeric exit code was not recorded, so this report does not assert a numeric code. |
| Verbatim live output | `provider=openai auth=consent_required reason=registration_selector_missing`<br>`provider=openai status=waiting_for_Tayo_browser_consent`<br>`provider=openai model=gpt-6.1-sol status=success stage=complete tool_result_ok=true`<br>`evidence_summary db=store.sqlite attempt_count=1 tool_call_count=1`<br>`run_id=01a16496-8ef0-77fa-80d9-d61e4cdcd1fa` |
| Consent and SIWC | Metadata says Tayo completed browser consent and the loopback callback was received. Source inspection confirms the run's selected OpenAI path uses Hull's SIWC manager and the implementation constructs a host ID in `urn:uuid:` form; the host ID itself is not printed. Successful callback and completion are consistent with acceptance, but the artifact does not separately record the server's host-ID validation result. `tool_result_ok=true` and the successful persisted tool result demonstrate that the requested tool interaction completed; the raw tool payload is intentionally omitted. |
| Credential boundary | The Hull OpenAI SIWC Keychain service name, source-inspected on this revision, is `com.hull.desktop.openai-siwc`. QA did not read any credential, including Jcode, OpenRig, Codex, or Claude credentials. No credential value is reported. |
| Tool-call row | **Supplied by live run, emitted from the example's post-shutdown, reopened Store readback:** `tool_call_row source=live call_id=01a16496-9d7f-741a-a356-179457ba3e6d result=success`. `tool_call_count=1`; there was one successful persisted tool effect in that readback. QA could not independently query the SQLite file because it was deleted with the temp directory. |
| Attempt row | **Supplied by live run, emitted from reopened Store readback:** `attempt_row source=live attempt=01a16496-8ef0-77fa-80d9-d61f7ce1cf4e state=Completed route=live-auth-proof-route`. |
| Usage row | **Supplied by live run, emitted from reopened Store readback:** `usage_row source=live attempt=01a16496-8ef0-77fa-80d9-d61f7ce1cf4e provider=openai model=gpt-6.1-sol status=ProviderReported input_tokens=331 output_tokens=68 cache_read_tokens=0 cache_write_tokens=0 cost_micros=1342 currency=USD price_catalog_revision=hull-api-standard-global-2026-10-22-v2`. |
| Retention | **Not retained.** The advisor metadata confirms `live_proof` used a temporary directory which was deleted on exit. The only supplied artifact is `~/.hull-proof/openai-2026-10-22T1709Z.txt`, plus its non-secret metadata file. The stdout rows above are the available live evidence, not an independently inspected database. |

The advisor-provided output and metadata are at `~/.hull-proof/openai-2026-10-22T1709Z.txt` and `~/.hull-proof/openai-2026-10-22T1709Z.meta.txt` on Tayo's machine. The evidence-copy file contains the verbatim rows shown above.

### Earlier unsuccessful attempts

These are **failed/aborted live-proof attempts**, not provider failures. They are included for traceability and must not be counted as API calls or evidence of provider behavior.

| Source | UTC/time and result |
|---|---|
| `live attempt, no API request` | The first `cargo run` attempt waited for consent and timed out after 600 seconds. Captured output contained only `provider=openai auth=consent_required reason=registration_selector_missing` and `provider=openai status=waiting_for_Tayo_browser_consent`; there was no completion, usage row, or provider API request. Exact start time was not preserved in the task output. |
| `live attempt, stopped before API request` | A second attempt started at `2026-10-22T17:04:53Z` with the same consent-waiting output. The advisor reported a Keychain password prompt had appeared during Tayo's Teams call, denied it, and stopped the attempt. The task was terminated before any provider API request or result. No credential value was read by QA. |

## Scripted Runtime and SQLite fallback

This is **scripted adapter evidence, not a live-provider fallback run**. On main at `3022913a38b1eee8810e1441a494e3adc2d38d4d`, QA ran the existing public integration test:

```text
cargo test --locked -p hull-runtime --test f3b_route_fallback public_runtime_falls_back_after_transient_failure_and_replays_from_sqlite -- --exact
```

Observed result: **1 passed, 0 failed**. The test uses the production Runtime and real SQLite Store with scripted adapters. It injects a transient failure on the primary route, completes on the secondary route, then closes and reopens SQLite. Its assertions verify:

| Source | Attempt/usage evidence after SQLite reopen |
|---|---|
| `scripted` | Attempt 1 is `Failed` on `primary-route` (`anthropic`, `claude-sonnet-5-5`). Its usage row is tied to that attempt, has 4 input tokens and cost 8 USD micros. |
| `scripted` | Attempt 2 is `Completed` on `secondary-route` (`openai`, `gpt-6-astra`). Its usage row is tied to that attempt, has 8 input tokens and cost 230 USD micros. |
| `scripted` | Both usage rows carry `hull_providers::PRICE_CATALOG_REVISION`, which is `hull-api-standard-global-2026-10-22-v2` on the tested revision. The test asserts two distinct persisted usage rows and the two persisted attempt states/routes. |
| `scripted` | Replaying the same command after reopen returns the original receipt and does not increase either adapter's call count. Reversing route order with the same command is rejected as a payload conflict. |

The test uses fresh generated attempt IDs but does not print their values; no IDs are invented here. Its temporary SQLite file is removed after the test. It proves the scripted fallback and reopen/replay path, not a live vendor failure. The live OpenAI run above had one attempt and did not run `--fallback-proof`.

## Stable live-proof binary procedure and current limitation

The advisor ran a binary built once, copied to the fixed path `~/.hull-proof/live_proof`, and invoked directly. QA inspected that binary's metadata without executing it: SHA-256 `f3a331bdd681ae4b1b9ddf3e2676584825b05096e57931e2e177d40afe3bf510`; its current signature is ad hoc (`Signature=adhoc`) and its identifier is `live_proof-666b274546d07649`.

For a future consented run, build once at the approved source revision, copy once to `~/.hull-proof/live_proof`, record source and binary SHA-256 values, and invoke that exact path directly. Do not use `cargo run` or rebuild/replace the binary between consent and the provider request. A stable local signing identity for surviving future rebuilds has not yet been configured or verified. Until it is, reusing the exact built binary is the safe documented procedure; any rebuild must be treated as a new binary and could require renewed Keychain authorization. No signing identity or Keychain credential was inspected by QA.

The live OpenAI proof is successful and priced. Remaining evidence limits are explicit: the live proof is single-attempt, its SQLite database was not retained, and the first-route-failure/two-attempt path is demonstrated by the separate scripted Runtime/SQLite test, not by a live provider failure.
