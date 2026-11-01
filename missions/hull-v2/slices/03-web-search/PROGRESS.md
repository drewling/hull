# Slice 03 progress

## Current state

Shared host bootstrap registers Exa/Tavily search and credential-free fetch for Runtime, CLI and App. Deterministic coverage exercises fallback/cooldown, source attribution, durable results, redirect target pinning, secret-free headers, cancellation and bounded fetch. A fake-provider CLI journey retains source links across Runtime restart. Redirected-DNS diagnostics now distinguish proposed destinations from followed redirects.

## Open gaps

- No real-model, configured-provider or full running-App acceptance has been shown. Demonstrate a source-backed search/fetch answer through App and CLI, including missing-key and unavailable outcomes.
- Optional extraction and native citations are not exposed and must not be claimed without end-to-end proof.
- All SPEC proof boxes remain open. Existing fake-provider/loopback tests and one unprovenance-captured direct network smoke do not close slice acceptance.
