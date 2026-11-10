# hull-providers

Provider transport, credentials, normalized streaming, route and fallback types, pricing.

- Entry: [src/lib.rs](src/lib.rs); the seam is [provider.rs](src/provider.rs), adapters in
  [adapters/](src/adapters).
- Allowed deps: `hull-core`.
- Requests carry their own run, attempt, route, messages and tools; no global current model.
- Runtime alone admits effects after a complete tool proposal; Runtime picks and persists fallback routes.
- Trap: a provider timeout does not prove a tool did not run. Retry generation, never replay an
  effect. Missing usage or price is unknown, not zero.
