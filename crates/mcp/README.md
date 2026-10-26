# hull-mcp

MCP sessions and transports, not a second harness. Start at [src/lib.rs](src/lib.rs). Runtime supplies the effect broker and retains execution authority.

Session keys isolate project, canonical root, transport/endpoint, credential revision and authorization context. Stdio identity includes program, arguments, working directory and explicit environment. Do not pool across different identities or expose secrets in debug output.

Every invocation calls the Runtime-owned broker immediately before transport dispatch. The broker records durable admission and validates scope, ownership and cancellation. It is a dispatch boundary, not a per-action user approval. The app must not receive a configured session or permissive broker callback.

Before admission, failure is a before-dispatch result. After admission, cancellation, timeout, session closure or ambiguous completion may be uncertain even if no send can be observed. Do not retry an ambiguous call automatically. Reconcile by persisted effect identity through Runtime. Dropping the broker future is not evidence of rollback.

Discovery and invocation use schema/catalog identity. Server annotations do not grant authority, and unsolicited callbacks must not be assigned to whichever seat is selected. [Protocol tests](tests/protocol.rs) exercise real local transports. They are not proof of every Runtime shutdown or recovery path.
