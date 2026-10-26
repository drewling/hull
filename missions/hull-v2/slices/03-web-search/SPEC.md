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
5. **Ordinary tools, untrusted content.** Page text and search snippets are evidence, not tool authority. Validate redirect destinations and do not silently change a public fetch into a local target or attach local credentials. Deliberate local-service work stays supported under the existing machine-work/root contract, without a blanket private-address ban. Cancellation, run ownership and output bounds remain unchanged. There are no consequence-based approval holds.

## Build-time redirect rule

For the slice's credential-free `web_fetch`, apply this concrete rule in the shared Runtime client, not an approval flow:

- Accept HTTP(S) GET URLs without embedded username/password. Use a dedicated fetch client with no browser cookie jar, provider credentials, client identity, caller-supplied authorization headers or automatic Referer. Never copy search-adapter headers into fetch requests. Build every redirected request from the safe fetch headers, not the prior request's headers. Record URLs with secret-bearing query values redacted where present.
- Disable automatic redirects and validate each Location before connecting. Resolve relative URLs against the current URL, normalize host/port and IPv4-mapped IPv6, resolve all candidate addresses, and pin the connection to the validated address set while retaining the URL host for TLS/Host. Revalidation must not be followed by a second unchecked DNS lookup or an implicit system proxy that chooses a different target. Use the existing reqwest default bound of ten redirect hops and report loops/exhaustion honestly.
- The initial caller-selected URL establishes the target scope. An initial mixed public/local address set is an explicit ambiguous-target result; a direct local address or unambiguous local name remains usable. Unspecified and multicast destinations are not HTTP service targets. If the initial resolved addresses are all globally routable, every followed hop must also resolve entirely to globally routable addresses. A mixed or non-global redirect result stops before any connection and returns the proposed destination and reason, without fetching its body. Classify the full address set, including loopback, private, link-local, unspecified, multicast and mapped addresses, not just a hostname string or IPv4 private-range check.
- A direct fetch of a local/private service is allowed without asking. Its redirect scope is the initial normalized origin (scheme, host, effective port) and checked address set; follow same-origin path redirects only within that set. An origin/address-scope change returns an explicit stopped-redirect result. The caller can deliberately fetch another local service in a separate direct request through ordinary tools. A page's redirect never expands that request's target scope or grants credentials.
- Keep original URL, followed destinations, final URL or stopped destination and reason in the bounded result/transcript. Existing cancellation and request/output bounds apply. At build time demonstrate public-to-public, public-to-loopback/link-local, mixed DNS/rebinding, mapped IPv6, direct-local same-origin and cross-origin redirects, plus absence of credential/Referer forwarding. Reuse worthwhile checks rather than adding a gate or mandatory suite.

Sources checked 2026-10-25: [RFC 9110 section 15.4](https://www.rfc-editor.org/rfc/rfc9110.html#section-15.4) describes rebuilding redirect requests and removing sensitive headers; [reqwest 0.13.5 redirect](https://docs.rs/reqwest/0.13.5/reqwest/redirect/) and [ClientBuilder](https://docs.rs/reqwest/0.13.5/reqwest/struct.ClientBuilder.html) expose redirect, Referer, proxy and resolver controls. The target-scope choice above is Hull's contract, not a claim that reqwest supplies DNS/target isolation by default. It does not change ordinary shell/MCP access or add blanket local-service denial.

## Proof contract

- [ ] A real seat searches, fetches and gives a source-backed final answer through app and CLI, with usable links and provider attribution, not only numbered tool output.
- [ ] Empty/failure fallback, 429 cooldown, exhaustion, truncation, failed fetch and unsupported native search have honest outcomes without leaking credentials or inventing content.
- [ ] Hostile page instructions and redirects do not change authority or credential handling. Normal local checks/review and existing UI review apply, with no new gate or mandatory test suite. Optional extraction/native citation paths are demonstrated if advertised.
