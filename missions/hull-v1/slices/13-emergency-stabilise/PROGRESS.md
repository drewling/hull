# Progress: Slice 13 Emergency stabilise

Status: active. The five owner-priority items remain in progress until each has evidence in its PR. This slice is not accepted.

## Lane 4: Backend size audit and trim

- [x] Simplify the largest dedicated App Runtime-data adapter (`crates/app/src/runtime_data/bootstrap.rs`) by consolidating its four bounded read paths. Production code is 49 lines shorter. Busy/Closed admission, Runtime/task error mapping, guard-through-join, and project-context readable fallback are unchanged. Strict App Clippy passed. One exact-head full-suite run timed out in a test unchanged by this PR; the cause is unknown. A full exact-head rerun passed 434 tests, 0 failed, 1 ignored. Send and persistence code was not changed. This completes this adapter trim only, not the full Lane 4 audit.
- [x] Simplify MCP transport initialization for GOAL's "Latest MCP support" requirement. Sharing setup prevents stdio and Streamable HTTP lifecycle, cancellation, and negotiated-version handling from drifting. This PR removes 21 net lines and preserves transport-specific options.
- [x] Trimmed duplicated capture-supervisor completion state in `crates/voice/src/capture.rs`: removed the `Arc<AtomicBool>` and `SetAtomicOnDrop`, deriving completion from the owned `JoinHandle`. Net source reduction: 10 lines. Stream ownership, cancellation admission, bounded ring, duration bounds, errors, and all existing capture regression tests remain. This is one voice-module trim, not completion of the broader audit.
- [x] Consolidated the identical OpenAI and Anthropic wire tool-name encoding, collision check, and tool-outcome text conversion in the shared adapter module. This supports GOAL.md item 3, broad model-provider support, by keeping tool-call semantics consistent across providers. It prevents adapter drift that could alias wire names or lose error, denial, unknown, or cancellation details. Request-send ordering, provider call/result correlation, persistence, and file mutation behavior are unchanged. Removed 47 duplicated helper lines from each adapter (94 total) and replaced them with 50 shared production lines. Including import and call-site edits, the production source is 39 lines shorter. Added one regression test for success, error, denied, unknown, and cancelled results. This is a scoped provider contribution, not completion of the wider Runtime/Store audit.
- [x] Validated the provider adapter contribution with `cargo fmt --all --check`, `git diff --check`, strict `hull-providers` Clippy, and all-target provider tests (152 passed).
- [ ] Simplify the OpenAI SIWC token lifecycle for GOAL 3, broad model-provider support, while preserving OAuth security and credential persistence. Draft PR #951 shares authorization-code/refresh request decoding, derives token and ID-token claim DTOs directly, and reuses UUID formatting; `openai_siwc.rs` is 85 production lines shorter. On exact branch head `687499c9`, strict provider Clippy passed and all 152 provider tests passed through the shared Cargo gate; formatting and diff checks passed. The broader rewrite remains incomplete and still needs full review of callback bounds, state/nonce/PKCE, ID-token checks, profile epochs and cross-process refresh locks, redaction, atomic persistence, refresh/revocation, and local credential clearing.
- [ ] Complete the wider backend audit. For each module, name the GOAL requirement and failure it serves, then report safe removals per PR.

## Lane 5: Footprint baseline

- [x] Run the existing five-sample 1/5/20-seat matrix with raw observations. The 2026-10-31 run passed QA artifact and provenance review. Its active Runtime-facade path and idle production-CLI path are split, so it is scoped production-path evidence, not an accepted GOAL 13 baseline.
- [x] Fix the fixture lifecycle reader to use a WAL-aware SQLite open with `PRAGMA query_only=ON` for its fixed SELECT statements. The disposable-database scope and possible WAL/SHM side effects are recorded in the run provenance.
- [x] Fix the isolated desktop fixture seeder to verify both the seeded seat and the default designated Lead created during normal Runtime startup. Exact-head strict Clippy and fresh-seed smoke passed; this verifies fixture state only, not desktop acceptance.
- [ ] Establish one production desktop/launcher host path for both idle and active states and report MCP session/connection counts by pooling key.
- [ ] Complete the required isolation and 1-to-20-to-1 growth/shrink checks on the accepted host path, then set memory budgets from that comparable baseline.

The 2026-10-31 medians, ranges, raw-artifact hashes, observed scaling deltas, and retained RSS drops are in [the footprint baseline](../../../../docs/qa/footprint-baseline.md#slice-13-split-path-rerun-2026-10-31). No approved absolute memory budget exists yet. The 20% proposal remains an investigation trigger, not a pass/fail cap. Do not claim GOAL 13 completion from these split-path measurements.

## Next

Build the smallest acceptance smoke first: launch one fixture seat through the actual desktop/launcher host, observe it idle and active in that same host, and expose read-only open-session counts by MCP pooling key. If that works, expand the same path to 1/5/20 seats and add the required isolation and grow/shrink evidence. Keep the Slice 04 U7 native app/frame workload separate.
