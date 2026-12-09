# hull-mcp

MCP sessions and transports (stdio, streamable HTTP and legacy HTTP+SSE). Not a second harness.

- Entry: [src/lib.rs](src/lib.rs); real-transport tests in [tests/protocol.rs](tests/protocol.rs).
- Allowed deps: `hull-core`.
- A session key is project, server name and config revision. Never pool across different keys.
  Calls share one connection and run concurrently.
- Trap: a call that may have been sent is never retried. An expired HTTP session fails
  the call; it does not reinitialize and replay.
