# hull-mcp

MCP sessions and transports (stdio and streamable HTTP). Not a second harness.

- Entry: [src/lib.rs](src/lib.rs); real-transport tests in [tests/protocol.rs](tests/protocol.rs).
- Allowed deps: `hull-core`.
- Session keys isolate project, canonical root, transport, credential revision and authorization.
  Never pool across different keys or print them.
- Every invocation goes through the Runtime-owned broker right before dispatch.
- Trap: a call that may have been sent is uncertain, never retried. An expired HTTP session fails
  the call; it does not reinitialize and replay.
