# Slice 03 live OpenAI fallback proof snapshot

Plan item: 03-foundation/F7

**Status:** Supplemental pinned evidence for the advisor-run live OpenAI `--fallback-proof` run from `2026-10-22T22:27:58.9Z` to `2026-10-22T22:28:31.7Z`. This is a new snapshot; no prior evidence report was edited. QA did not execute the provider run. The advisor supplied run metadata and stdout; QA independently read selected non-secret fields from the retained SQLite database and verified local artifact hashes.

No access tokens, authorization URLs, headers, private prompts, transcript contents, or credential values are included. The retained database and transcript artifacts remain local to the authorized host; only their SHA-256 digests are recorded here.

## Run provenance

| Field | Evidence and source |
|---|---|
| Run attribution | **Supplied by advisor and present in stdout:** primary route labeled `source=injected` ended `Failed`, followed by the real OpenAI secondary route labeled `source=live` ending `Completed`. |
| Run time | **Supplied by advisor:** start `2026-10-22T22:27:58.9Z`, end `2026-10-22T22:28:31.7Z`. The file-write times (`proof.txt` 22:28:28Z, SQLite 22:28:31Z) are consistent with that interval. |
| Source revision | **Supplied by advisor:** `77b1bc6` on `main`; full revision not supplied. Binary SHA-256 is independently confirmed below. |
| Exact invocation and exit code | **Supplied by advisor:** `"$HOME/.hull-proof/live_proof_223" --provider openai --model gpt-6.1-sol --evidence-dir "$HOME/.hull-proof/openai-fallback-20261022T2228Z" --fallback-proof`; exit code `0`. |
| Verbatim live output | **Supplied stdout, SHA-256 verified by QA:** `provider=openai model=gpt-6.1-sol status=success stage=complete tool_result_ok=true`. The same stdout records `auth=consent_required reason=registration_selector_missing` and `status=waiting_for_Tayo_browser_consent` before completion. |
| Persisted run | **Observed by QA in SQLite:** run `01a165ba-c9bb-7539-94e3-bc8e8db092be`, state `completed`. |
| Consent | **Supplied by advisor and visible in stdout:** advisor-lead ran the proof with Tayo present; stdout records `consent_required` followed by `waiting_for_Tayo_browser_consent` before completion. |
| Host / toolchain | Not included in supplied run metadata; not asserted. |

## Persisted attempts and usage

Usage and attempt state were read from the retained SQLite file with read-only queries over the attempt and usage records. The stdout explicitly labels each attempt and usage row `source=injected` or `source=live`; those provenance labels are not stored in the database itself.

| Source | Attempt ID | Persisted attempt | Persisted usage |
|---|---|---|---|
| `injected` (as printed in stdout) | `01a165ba-c9bb-7539-94e3-bc8f0babfa73` | `Failed`, route `live-auth-proof-primary` | `Unknown`; no token counts or cost. Route metadata is OpenAI `gpt-6.1-sol`; catalog revision is present, but no priced usage was recorded. |
| `live` (as printed in stdout) | `01a165ba-c9bb-7539-94e3-bc9011b745cb` | `Completed`, route `live-auth-proof-secondary` | `ProviderReported`; OpenAI `gpt-6.1-sol`; 331 input / 68 output tokens; cache read/write 0/0; `1342` USD micros; price catalog revision `hull-api-standard-global-2026-10-22-v2`. |

This run therefore has two distinct persisted attempts and a separate usage record for each. The primary attempt is explicitly not represented as priced/live usage: its persisted usage is `Unknown` with null tokens and cost.

## Persisted tool result

**Observed by QA in SQLite; live attribution supplied by the advisor:** call ID `01a165ba-e252-70bb-841a-58790bebefe7`, tool `project.write_file`, effect state `settled`, outcome status `success`. One tool-effect row was present in the database. Raw arguments and result details are intentionally omitted.

## Artifact integrity hashes

SHA-256 values were computed on the supplied local artifacts. Transcript contents were not opened or copied into the repository.

| Local artifact | SHA-256 |
|---|---|
| `$HOME/.hull-proof/openai-fallback-20261022T2228Z.txt` (advisor-supplied stdout) | `4cb93c198530fb1a0a27d4d94cf91197c06ad0ef023dc664c9285f5fcc8469a1` |
| `$HOME/.hull-proof/live_proof_223` (advisor-supplied signed binary; identifier `com.hull.desktop.live-proof`) | `a413f2584399fe7fe0ddf4def46aac6d5127c64d1962101962f52d07a44b39a3` |
| `project/proof.txt` (37 bytes; generic proof artifact) | `73b2f0257131c9c01340d2481265a2e0550e03a90b1e029fb95774d6911467b8` |
| `store.sqlite` (262,144 bytes) | `ce98a2e6ac837cd8523d062952545c23bf926cc34d0705a6b8ef908153f15c8e` |
| `artifacts/01a165ba-c9bb-7539-94e3-bc8b8b991146/transcripts/01a165ba-c9bb-7539-94e3-bc8e8db092be-01a165ba-c9bb-7539-94e3-bc9011b745cb-1.json` | `6528ab09736098d8a916bf0fa8d64552676564d8b52a0651ba890e80a1663bea` |
| `artifacts/01a165ba-c9bb-7539-94e3-bc8b8b991146/transcripts/01a165ba-c9bb-7539-94e3-bc8e8db092be-01a165ba-c9bb-7539-94e3-bc9011b745cb-2.json` | `bc5fd1e18443c01706115b6d7680daea16f140ef780751a124524fd0fc47c0a7` |
| `artifacts/01a165ba-c9bb-7539-94e3-bc8b8b991146/transcripts/01a165ba-c9bb-7539-94e3-bc8e8db092be-01a165ba-c9bb-7539-94e3-bc9011b745cb-3.json` | `fa119c7bfbcccdfd307589692ebecdae09974c23dcd4300bc22a1108196070d5` |

## Verification boundary

QA independently verified the run ID/state, two attempt IDs and states, per-attempt usage status, live-attributed provider/model/tokens/cost/catalog revision, the single settled successful tool effect, and hashes for the stdout, binary, database, proof artifact, and transcript artifacts. The stdout contains the verbatim success line and records `attempt_count=2`, `tool_call_count=1`, both source labels, usage rows, and the call result. The advisor supplied the command, exit code, source revision, timing, binary identity, and consent context. The inner `project/proof.txt` contains only a generic success line. This record does not claim an independent replay/reopen experiment by QA, nor does it claim that the injected primary failure was a live provider failure.
