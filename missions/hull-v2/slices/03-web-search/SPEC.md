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

After slice 02. Reconciled against main `79f9e576` and [merged research #495](../../../../docs/research/hull-v2-web-search.md) on 2026-10-25. Jcode's configurable local engines and Claude's built-in search are not one provider API; numbered results alone do not guarantee citations. Hull keeps the [GOAL-V2](../../../../GOAL-V2.md#03-web-search-and-fetch) Exa/Tavily starting adapters and separate fetch tool, using an explicit provider seam rather than claiming vendor parity. One autonomy switch applies, with no search permission prompt or new approval layer.

## Observable requirements

1. **Configured bounded search.** Runtime exposes `web_search(query, max_results=8)`, bounded to 20 results, through app and CLI. Each result retains title, URL and snippet plus provider attribution and partial/empty/unavailable status. Ordered configured adapters start with Exa and Tavily; verify their current API at implementation. A native-search preference applies only to a supported configured model route that can preserve the same attribution contract. Do not promise Jcode's engine catalog or Claude's backend selection.
2. **Honest fallback.** A failed or empty search tries the next configured usable route, recording why. HTTP 429 puts that provider on `Retry-After` cooldown, default 60 seconds when absent, without sleeping all other routes or hot retries. Exhaustion is an explicit result, not invented sources. Secrets come from the existing secure/environment-backed configuration and never URLs, transcript or errors. This spec does not buy a subscription or turn every configured search call into an approval prompt.
3. **Separate fetch with attribution.** `web_fetch(url, prompt?)` returns readable Markdown, original/final URL, retrieval time and explicit truncation near the existing 20K-token target. Optional small-model extraction identifies the source and additional call/usage instead of posing as the fetched page. Authenticated, unsupported, oversized or failed pages have useful outcomes; there is no implicit browser/login flow or copied local credential.
4. **Source-backed final answers.** Preserve provider/source URLs through durable tool results and into the seat's final answer. Show which fetched source supports an extracted answer, and retain native citations when a supported provider supplies them. The user can follow usable cited links in app or CLI; unavailable sources and unsupported native citation transport stay explicit. Numbered search hits alone are not acceptance evidence that the final answer cites its claims.
5. **Ordinary tools, untrusted content.** Page text and search snippets are evidence, not tool authority. Validate redirect destinations and do not silently change a public fetch into a local target or attach local credentials. Deliberate local-service work stays supported under the existing machine-work/root contract, without a blanket private-address ban. Cancellation, run ownership, output bounds and the three ask-first limits remain unchanged.

## Proof contract

- [ ] A real seat searches, fetches and gives a source-backed final answer through app and CLI, with usable links and provider attribution, not only numbered tool output.
- [ ] Empty/failure fallback, 429 cooldown, exhaustion, truncation, failed fetch and unsupported native search have honest outcomes without leaking credentials or inventing content.
- [ ] Hostile page instructions and redirects do not change authority or credential handling. Normal local checks/review and existing UI review apply, with no new gate or mandatory test suite. Optional extraction/native citation paths are demonstrated if advertised.
