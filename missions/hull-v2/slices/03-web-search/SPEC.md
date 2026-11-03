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

After slice 02. [GOAL-V2](../../../../GOAL-V2.md#03-web-search-and-fetch) defines Hull's starting Exa/Tavily adapters and separate fetch tool. This is not a claim of vendor parity. Web content is untrusted evidence, never tool authority. Ordinary search and fetch follow one-switch autonomy without consequence-based approval holds.

## Observable requirements

1. **Bounded, attributed search.** `web_search(query, max_results=8)` accepts 1 to 20 results and returns titles, URLs and snippets with provider attribution and explicit partial, empty or unavailable status. Try configured usable providers in order. A supported model-native route may be used only if it preserves the same source contract.
2. **Honest fallback and secrets.** Try each usable route once per call. On 429, honor `Retry-After`, defaulting to 60 seconds when absent, without hot retries or blocking other providers. Report exhaustion and provider failures without inventing sources. Credentials remain in the existing secure/environment-backed configuration and never appear in project settings, arguments, URLs, results or errors.
3. **Separate credential-free fetch.** `web_fetch(url, prompt?)` accepts only HTTP(S) URLs without username/password userinfo. It returns readable Markdown, original/final URL, retrieval time and explicit truncation near the 20K-token target. Redact secret-bearing query values in persisted original, final and stopped-destination URLs. Optional extraction must identify the source and extra model usage separately. Unsupported, authenticated, oversized and failed pages return useful outcomes; there is no implicit login or browser flow.
4. **Protect redirect scope.** Fetch sends no provider credentials, cookies, client identity, caller authorization or automatic Referer. Validate and pin every redirect destination before connecting, keep public requests public, and keep a direct local/private request within its original origin and checked address set. Explicit local-service work remains allowed. Return the proposed stopped destination and reason without fetching it, with secret-bearing query values redacted in persisted URLs. Handle mapped IPv6 and the complete resolved address set; do not rely on an unchecked second DNS lookup or system proxy.
5. **Keep sources and control boundaries.** Preserve source URLs, provider attribution and bounded redirect outcomes through durable tool results into app/CLI answers. Retrieved text cannot override root checks, run ownership, human control or cancellation. Preserve request/output limits and do not fetch a redirect body after a scope change.

## Proof contract

- [ ] KEEP: this is the feature (already live-proven, only the tick is missing). A real seat searches, fetches and gives a source-backed answer through app and CLI with usable links and provider attribution.
- [ ] SIMPLIFY: one 429 and one failed fetch show an honest message. Empty/failing fallback, 429 cooldown, exhaustion, truncation, failed fetch and unsupported native search produce honest, secret-safe outcomes.
- [ ] SIMPLIFY: keep one hostile-page check and one redirect-to-local block. Drop mixed-address and extraction/citation demos. Hostile page instructions and public/local, mixed-address and direct-local redirects cannot change authority or credential handling. Demonstrate cancellation and bounds. Optional extraction/citations are demonstrated only if advertised. Use normal checks and review, with no new gate.
