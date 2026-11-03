# Slice 03 progress

## Current state

Shared host bootstrap registers web search and credential-free fetch for Runtime, CLI and App. Search tries a supported active-route native capability first, then credential-free DuckDuckGo, then configured Exa/Tavily providers. OpenAI and Anthropic adapters return bounded, attributed results with citation-backed snippets; missing snippets are omitted so incomplete native results fall through. Deterministic coverage exercises route scoping, fallback/cooldown, source attribution, durable results, redirect target pinning, secret-free headers, cancellation and bounded fetch. A fake-provider CLI journey retains source links across Runtime restart. Redirected-DNS diagnostics distinguish proposed destinations from followed redirects.

The transcript can expand and copy persisted structured search and fetch results. Displayed text and result counts are bounded, embedded URLs in untrusted text are redacted, and fetched links expose only a validated origin. Parsing tests cover the saved result states; full running-App acceptance remains open.

## Open gaps

- No real-model, configured-provider or full running-App acceptance has been shown. Demonstrate a source-backed search/fetch answer through App and CLI, including missing-key and unavailable outcomes.
- Optional extraction and native citations are not exposed and must not be claimed without end-to-end proof.
- All SPEC proof boxes remain open. Existing fake-provider/loopback tests and one unprovenance-captured direct network smoke do not close slice acceptance.
