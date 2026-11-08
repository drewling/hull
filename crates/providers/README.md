# hull-providers

Provider transport, credentials, normalized streaming, provider routing types and pricing. Start at [src/lib.rs](src/lib.rs) for exports, [provider.rs](src/provider.rs) for the Provider seam, and [adapters](src/adapters) for OpenAI and Anthropic implementations.

- Requests own immutable run, attempt, route, messages and tools. Shared adapters do not mutate a global current model.
- Streams distinguish text fragments, incomplete tool arguments, complete proposals, usage and termination. Runtime alone admits effects after complete proposals.
- OpenAI and Anthropic share cancellation-aware HTTP sends and bounded, cancellation-aware error-body reads, transport error mapping, SSE framing and rate-limit window extraction. Their request/response schemas, event validation and provider-specific error envelopes remain in their adapters. Anthropic extracts system messages before mapping conversation roles; a defensive protocol error remains if a system role ever reaches that later mapping branch.
- [fallback.rs](src/fallback.rs) defines the route, capability, credential-reference and failure-classification types used by Runtime. Runtime selects and persists fallback routes before dispatch.
- A provider timeout does not prove a tool failed to run. Retry generation, never replay a completed or uncertain effect as a transport retry.
- [pricing.rs](src/pricing.rs) pins catalog revisions and exact cost units. Missing usage or price remains unknown, not zero. Failed and cancelled attempts may still cost money.

Credential resolution stays in auth/adapter services and secrets stay out of diagnostics. Provider failures retain typed lower-level causes through `Error::source()` while keeping their public Display/Debug output redacted and stable. Cancellation tokens propagate through attempts, but durable cancellation remains a Runtime/Store responsibility. See [durability and events](../../docs/architecture/durability-and-events.md) for accounting and settlement.
