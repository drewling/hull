# hull-core

Shared domain values: ids, scope, messages, events, workflow commands, usage, todos, user model.

- Entry: [src/lib.rs](src/lib.rs).
- Allowed deps: none inside Hull. No SQL, network, audio or GPUI.
- Domain meaning follows GOAL.md. Persistence is Store, execution is Runtime, presentation is App.
- Trap: a provider-native tool-call ID is not a Hull tool-call or effect ID. Keep the native ID
  across proposals and results, and never invent a replacement.
