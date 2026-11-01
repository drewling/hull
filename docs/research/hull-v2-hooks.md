# Hooks: Claude Code and Jcode

Checked 2026-10-25. These are reference implementations, not Hull requirements.

- Claude uses event/matcher settings and stdin/stdout JSON; blocking semantics vary by event. Jcode uses TOML/environment command hooks, with synchronous pre-tool vetoes and detached observers. Their transports and event sets are not interchangeable.
- Hull's current six events, command subset, recording, and 60-second default are defined by the [Slice 02 SPEC](../../missions/hull-v2/slices/02-hooks/SPEC.md) and [GOAL-V2](../../GOAL-V2.md#02-hooks). Hooks are ordinary automation under the one-switch autonomy contract: no approval or reapproval layer. A successful hook process is not proof its external effects were recorded.

**Sources:** [Claude hooks reference](https://code.claude.com/docs/en/hooks), checked 2026-10-25; Jcode [`docs/HOOKS.md`](https://github.com/1jehuang/jcode/blob/7b7e4ec7714641e43c188ad8b84ded73b95266f7/docs/HOOKS.md), pinned to `7b7e4ec7714641e43c188ad8b84ded73b95266f7`.