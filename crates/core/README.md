# hull-core

Shared domain values, with no SQL, network or GPUI dependency. Start at [src/lib.rs](src/lib.rs).

- [ids.rs](src/ids.rs), [scope.rs](src/scope.rs) and [context.rs](src/context.rs): typed identities, scope and pinned run ownership.
- [messages.rs](src/messages.rs): normalized messages and tool correlation, independent of provider wire formats.
- [events.rs](src/events.rs) and [workflows](src/workflows): operational transitions and command values.
- [usage.rs](src/usage.rs), [todo.rs](src/todo.rs), [user_model.rs](src/user_model.rs) and [voice.rs](src/voice.rs): shared feature values and seams.

A provider-native call ID is not a Hull tool-call or effect ID. Preserve the original native ID across tool proposals and results. Runtime joins it to the originating attempt and persisted effect, rejects conflicting or orphaned results, and never invents a replacement native ID. Incomplete argument fragments cannot dispatch.

Domain meaning lives in [domain.md](../../docs/architecture/domain.md). Operational persistence belongs to Store, execution to Runtime, and presentation state to App. Add shared values here only when they cross those boundaries.
