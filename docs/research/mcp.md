# MCP

Checked 2026-10-21 UTC for GOAL.md requirement 2. Research, not a compatibility certification. No server was installed or exercised for this report.

## Current OSS examples and authoritative baseline

1. **[Official Rust SDK / RMCP](https://github.com/modelcontextprotocol/rust-sdk/tree/c960b4b841dddca570e00a6f583986dbf78621dc)**, commit 2026-10-20; slice architect independently verified published stable `rmcp 3.6.0` on 2026-10-20 ([versioned docs](https://docs.rs/rmcp/3.6.0/rmcp/)). Its [README](https://github.com/modelcontextprotocol/rust-sdk/blob/c960b4b841dddca570e00a6f583986dbf78621dc/README.md) identifies support for stable protocol `2026-07-28` and compatibility with `2025-11-25` and earlier. It documents 3.x migration, child-process and Streamable HTTP transports, explicit client lifecycle modes and cancellation. Its pinned transport table and [explicit legacy transport note](https://github.com/modelcontextprotocol/rust-sdk/blob/c960b4b841dddca570e00a6f583986dbf78621dc/README.md#L1625-L1710) state that it does **not** provide the old two-endpoint HTTP+SSE transport. Use as the protocol implementation, not a hand-built JSON-RPC stack.
2. **[Goose MCP client](https://github.com/aaif-goose/goose/blob/7143dddf732be1b259f2fde83f225b44d10caf71/crates/goose/src/agents/mcp_client.rs)**, commit 2026-10-21, Apache-2.0. A real host using RMCP, request cancellation, per-session correlation, paginated tools/resources/prompts and elicitation routing. Study its isolation boundaries, do not copy its application framework.
3. **[jcode](https://github.com/1jehuang/jcode)**, MIT, local fork `bbdca493d97f6473b71a248764d13bc9c9b803fb`, inspected 2026-10-21. `crates/jcode-base/src/mcp/pool.rs:1-48` shares server processes and suppresses duplicate connection attempts. `http.rs:93,246-267,385-396` controls interactive authorization versus background requests. `oauth.rs:158,255,498` contains discovery, authorization and refresh entry points. Study operational behavior and port applicable tests, not its whole bespoke protocol layer.

The [official specification](https://modelcontextprotocol.io/specification/2026-07-28), checked 2026-10-21, identifies `2026-07-28` as latest. Its current overview treats tasks and MCP Apps as optional negotiated extensions. The SDK README's broad feature list is not grounds to treat every feature as mandatory core. **Protocol text wins over SDK marketing when they differ.**

Context7 `/websites/rs_rmcp_rmcp` resolved and queried 2026-10-21. [ClientLifecycleMode](https://docs.rs/rmcp/latest/rmcp/service/enum.ClientLifecycleMode.html) and [ClientServiceExt](https://docs.rs/rmcp/latest/rmcp/service/trait.ClientServiceExt.html) confirm Initialize, Discover and Auto modes. These are documentation checks, not compiled examples or evidence of a specific released version selected for Hull.

## Recommendation

**Inference supported by official SDK and Goose's client:** wrap RMCP 3.6.0 behind Hull-owned connection/tool types. Initial transport support: stdio and Streamable HTTP, with negotiated protocol/capabilities, pagination, tool-list changes, resources/prompts, cancellation and explicit bounded timeouts. Do not claim compatibility with legacy two-endpoint HTTP+SSE: the current RMCP line deliberately omits it. If real target servers require that obsolete transport, treat a separately sandboxed compatibility proxy/dependency as an explicit later decision, not an implied adapter. Preserve negotiated capabilities in diagnostics. Do not advertise optional features before implementing their handlers. Slice 02 should pin/test 3.6.0 or a later selected stable release; do not depend on `main` blindly.

**Inference from jcode's pool and Goose's per-session correlation:** share a connection only across identical endpoint, credential, project/root scope and capability context. Never key only by display name. A global process pool must not merge roots, permissions or elicitation recipients across projects. A bad server is isolated, with per-call limits and reconnect cooldown. Retain safe schema caching but invalidate on tool-list changes.

**Security requirements, informed by the [MCP security guidance](https://modelcontextprotocol.io/specification/2026-07-28/basic/security_best_practices) and jcode's background-auth controls:** explicit user consent for connections and tool authority, validated OAuth state and resource binding, no token passthrough, no secrets in logs. Store credential handles outside project files. Background failures create one actionable authentication item rather than repeatedly opening login windows. Sampling/elicitation must never bypass Hull's action policy or disclose unrelated project data. Server descriptions and tool annotations are untrusted input.

## UI evidence

[Snowflake MCP connectors](https://mobbin.com/screens/d3176296-d42b-4eb1-8e95-db8005143ca9), searched and high-resolution image inspected 2026-10-21: dedicated settings category, connector search, Browse connectors, Add custom, empty state and an explicit disclosure that web-search requests leave the service. Adapt the disclosure and empty-state clarity. Hull additionally needs transport, negotiated version, auth status, enabled project scope, retry and disconnect actions. The extra states are Hull requirements, not verified Snowflake behavior. Mobbin grants no code licence.

## Licence and proof gates

RMCP [LICENSE](https://github.com/modelcontextprotocol/rust-sdk/blob/c960b4b841dddca570e00a6f583986dbf78621dc/LICENSE) explicitly describes transition from MIT to Apache-2.0, retained MIT contributions without relicensing consent, and CC-BY-4.0 non-spec documentation. Do not label the entire current project simply MIT. Keep applicable notices for the exact release. No source was copied in this slice.

Foundation proof: negotiate modern and legacy fixtures, reject unsupported versions, paginate, handle changed schemas, cancel a hanging tool, refresh/deny OAuth, restart a child and prove two projects cannot see each other's roots or elicitation. SDK availability does not itself prove Hull's end-to-end support.
