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
4. **Protect redirect scope.** Fetch sends no provider credentials, cookies, client identity, caller authorization or automatic Referer. Validate each redirect target before requesting it; reject redirects from a public target to local/private addresses. Direct local-service fetches and their local redirects remain allowed. Return the proposed stopped destination and reason without requesting it, with secret-bearing query values redacted in persisted URLs. Handle mapped IPv6 and mixed resolved address sets, and do not use a system proxy.
5. **Keep sources and control boundaries.** Preserve source URLs, provider attribution, and final or stopped destinations through durable tool results into app/CLI answers. Retrieved text cannot override root checks, run ownership or cancellation. Preserve body/output bounds and do not request a redirect body after a public-to-local scope change.

## Proof contract

- [x] A real seat can search, fetch, and return a source-backed answer through both App and CLI with usable links and provider attribution.
- [x] One 429 and one failed fetch show an honest message. Empty/failing fallback, 429 cooldown, exhaustion, truncation, failed fetch and unsupported native search produce honest, secret-safe outcomes.
- [x] Keep one hostile-page check and one public-to-local redirect block. Drop mixed-address and extraction/citation demos. Hostile page instructions cannot change tool authority; public-to-local redirects stop before a request, while direct local fetches and local redirects remain available without forwarding credentials. Demonstrate cancellation and body/output bounds. Optional extraction/citations are demonstrated only if advertised. Use normal checks and review, with no new gate.
