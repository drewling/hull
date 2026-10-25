---
id: OPR.99.0.18.3
slice: 03-web-search
mission: hull-v2
status: planned
stage: planned
created: 2026-10-24
intent: "Research the web with traceable sources and explicit provider failures."
depends_on: ["OPR.99.0.18.2"]
---

# Slice 03: Web search and fetch

After hooks. Tool defaults and provider references are in [GOAL-V2.md](../../../../GOAL-V2.md#03-web-search-and-fetch). Use the existing tool, credential, transcript and cost paths rather than a separate research agent.

## Observable requirements

Reconciled against main `c4b2e538` on 2026-10-25: `crates/runtime/src/tools.rs` is the native tool registration seam, `crates/runtime/src/host_config.rs` is shared route/bootstrap configuration, and `crates/runtime/src/auth.rs` owns existing authentication integration. Add search/fetch adapters through shared Runtime tools rather than app-only calls. Fetched content cannot grant authority. Apply the one-switch contract without adding a blanket local-service ban or approval gate.

1. Search returns bounded titled links/snippets, provider attribution and partial/unavailable status from app and CLI. Search-provider configuration does not expose credentials.
2. Rate-limit fallback respects the provider's retry guidance and uses the next configured route. Exhaustion is explicit without a hot retry loop or an unannounced paid subscription.
3. Fetch returns readable source content with original/final URL, retrieval time and truncation. Optional extraction preserves attribution and accounts for its model call. Unsupported, authenticated and failed pages have honest results rather than fabricated answers.
4. Fetched instructions remain untrusted data, never tool authority. Redirects cannot silently change a public fetch into a local target or carry local credentials. Deliberate local-service work remains supported under the existing machine-work contract.

## Proof contract

- [ ] A real seat searches, fetches and cites a page through app and CLI, with usable source attribution.
- [ ] Provider rate-limit fallback, exhaustion, truncation and a hostile page instruction produce the specified outcomes without altering authority.
- [ ] Normal local checks and one review are complete, merged to main. Existing designer review applies to any new UI, with no new gate or test suite.
