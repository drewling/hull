# Slice 03 progress

Planned, not started. Follows V2 slice 02. Reconciled from [research #495](../../../../docs/research/hull-v2-web-search.md) against main `79f9e576`. Lead assigns these ordered capability steps. New paths are proposed modules. Keep existing one-switch autonomy, shared Runtime and normal SOP, with no search approval feature.

## Next, in order

1. **Configured search with honest fallback.**
   - Files: new `crates/runtime/src/web_search.rs`, registration in `crates/runtime/src/tools.rs` / `tool_schema.rs` and `lib.rs`, shared loading in `crates/runtime/src/host_config.rs`, existing `crates/runtime/src/auth.rs` credential integration. Extract provider adapters into a focused submodule rather than growing the Runtime loop.
   - Build: bounded query/results contract, ordered Exa/Tavily adapters after checking current primary APIs, secret-safe configuration, attribution and empty/failure fallback. Add per-provider 429 cooldown without blocking other configured routes. Native search is conditional on an actual supported model-route/result contract, not assumed because another product has it.
   - Done check: public Runtime/app/CLI search returns titled URLs/snippets with the actual provider; empty/failing first route falls back, 429 honors cooldown, and exhaustion returns unavailable without a hot loop or leaked secret. Show explicit unsupported-native behavior. Do not purchase a plan to satisfy this step.
2. **Source-preserving fetch and extraction.**
   - Files: new `crates/runtime/src/web_fetch.rs`, the shared tool/schema registration above, existing HTTP/provider request path and usage accounting in `crates/runtime/src/lib.rs`; no separate app HTTP client.
   - Build: readable Markdown, original/final URL, time, truncation and honest errors; checked redirects and no implicit credential forwarding. Optional prompt extraction uses an existing configured small-model route with attributed output and recorded extra usage. Keep deliberate local-service work possible under the existing machine/root rules.
   - Done check: fetch a readable page and an unsupported/failed one, observe final URL and truncation, cancel an owned request, and verify a hostile instruction/redirect does not gain authority or local credentials. If extraction is exposed, show its source and additional usage rather than silently claiming plain fetched text.
3. **Cited answers through both entry points.**
   - Files: Runtime tool result/transcript path in `crates/runtime/src/lib.rs`, `crates/runtime/src/cli.rs`, `crates/app/src/runtime_data/bootstrap.rs`, `crates/app/src/runtime_data/transcript.rs` and `crates/app/src/transcript.rs`; preserve existing provider citation transport where supported.
   - Build: carry actual source/provider attribution through saved results to final answers, with usable links and explicit unavailable results. Reuse existing transcript/link presentation and error states, not a second research view or fake citation object.
   - Done check: a real seat searches, fetches and produces a final answer with usable supporting links through app and CLI. Search output numbering alone does not pass. Restart retains source-bearing results; any advertised native citations are shown end to end. Reuse earlier fallback/error evidence and a tiny real cheap-model call per AGENTS.md, then existing review/designer workflow. No new gate or mandatory suite.

## Acceptance gaps

All SPEC proof boxes remain unchecked. Research compares provider surfaces, not a shipped adapter catalog or proof of final-answer citations. Search/fetch, optional extraction and any advertised native integration need real evidence. No provider subscription or paid plan is authorized by this specification.
