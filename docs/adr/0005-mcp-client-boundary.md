---
title: Negotiated MCP behind a Hull client boundary
created_at: 2026-10-21
kind: adr
---

# ADR 0005: Negotiated MCP behind a Hull client boundary

Disposition: accepted 2026-10-21.

Open foundation items: validate the published SDK version, features, MSRV/build and transport/lifecycle matrix below. Decision acceptance does not substitute for those checks.

## Verified baseline

On 2026-10-21, the [official Rust SDK README](https://github.com/modelcontextprotocol/rust-sdk/blob/c960b4b841dddca570e00a6f583986dbf78621dc/README.md), commit 2026-10-20, identifies stable protocol `2026-07-28`, compatibility with `2025-11-25` and earlier, and explicit Initialize/Discover/Auto client lifecycle modes. [Goose's RMCP client](https://github.com/aaif-goose/goose/blob/7143dddf732be1b259f2fde83f225b44d10caf71/crates/goose/src/agents/mcp_client.rs) is the independent host reference. The [registry](https://crates.io/api/v1/crates/rmcp) reported stable RMCP **3.6.0**, updated 2026-10-20. This is version discovery, not an integration test.

The SDK README explicitly says the old two-endpoint HTTP+SSE transport is a non-goal and is not shipped. Legacy protocol negotiation over supported transports must not be advertised as legacy SSE support. The protocol specification outranks a broad SDK feature list, especially for optional tasks or MCP Apps extensions. [Specification](https://modelcontextprotocol.io/specification/2026-07-28).

## Accepted decision

Use official RMCP behind `hull-mcp`, with stdio child processes and Streamable HTTP first. Candidate stable version is 3.7.0 as reported by crates.io on 2026-10-23; the exact pin and selected features still require locked resolution and build/transport validation. Do not copy jcode's bespoke JSON-RPC stack or depend on SDK `main`. Do not implement a legacy SSE transport until an actual supported-server requirement justifies and tests it.

Preserve negotiated protocol/capabilities in diagnostics and expose normalized descriptors/results to the runtime. Support paginated tools/resources/prompts, schema/list changes, cancellation and bounded request/connect timeouts appropriate to the negotiated protocol. Optional extensions are enabled only with implemented handlers and advertised capabilities. Modern discovery and legacy initialize flows must have separate fixtures.

Pool sessions only for the same endpoint/transport, credential reference/revision, project/root scope and capability/authorization context. Never pool by display name alone. Route roots, sampling and elicitation to the correct originating project/run. Background authentication creates one actionable status/decision item, not repeated login windows. Credentials stay in the vault, tool metadata is untrusted, and SDK callbacks cannot bypass the runtime effect policy.

A timeout/reconnect is not permission to replay an unknown remote effect. Preserve effect/call correlation across cancellation and restart. Data/credential isolation applies to schema caches and SDK automatic retries/caches as well as the connection pool. Inspect any multi-round-trip automatic behavior before enabling it around consequential calls.

## Alternatives and consequences

Reject a second protocol implementation for convenience and an unscoped global server-process pool. Tradeoff: current protocol support requires deliberate compatibility fixtures and release checks, not merely adding the crate. The SDK licence is transitioning MIT/Apache with retained MIT contributions and separately licensed docs, so exact release notices must be audited rather than assigning one blanket repository licence.

## Acceptance

Exercise real stdio/HTTP test servers plus deterministic modern/legacy lifecycle fixtures. Test unsupported versions, pagination, schema changes, hung-call cancellation, credential refresh/denial, child restart, cross-project roots/elicitation isolation and uncertainty after interrupted calls. Foundation support is proven by this end-to-end matrix, not the README. [Validation mapping](../architecture/validation.md).
