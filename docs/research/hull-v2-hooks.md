# Hook systems: Claude Code and jcode

Checked 2026-10-25. This note compares the public hook surfaces, not a promise that Hull must clone either one.

## Events and configuration

| System | Events and config shape |
| --- | --- |
| Claude Code | Event names include `SessionStart`, `UserPromptSubmit`, `PreToolUse`, `PermissionRequest`, `PostToolUse`, `PostToolUseFailure`, `SubagentStart`, `SubagentStop`, `Stop`, `PreCompact`, and `SessionEnd`, among others. JSON settings use `hooks` → event → matcher groups → hook handlers. User/project/local settings, managed policy, plugins, skills and agents can supply hooks. |
| jcode | Eight TOML keys: `pre_tool_transform`, `turn_start`, `turn_end`, `session_start`, `session_end`, `pre_tool`, `post_tool`, `post_tool_feedback`. `~/.jcode/config.toml` `[hooks]` accepts command strings or arrays; `JCODE_HOOK_*` environment overrides win, and an empty override disables that hook. |

## Output and recording

- Claude Code hooks can receive event JSON on stdin and return control/output through stdout. Exit `0` succeeds, exit `2` blocks for events where blocking applies, and other exit codes generally produce a non-blocking error. Structured JSON supports event-specific decisions and context. Output is surfaced to the session for some events, and hook execution/output is also recorded in [debug logs](https://code.claude.com/docs/en/hooks). Those logs are not specified as a durable structured event journal, so a required audit trail should be written by the hook.
- [Claude Code command hooks](https://code.claude.com/docs/en/hooks#command-hook-fields) default to a 600-second timeout, while some synchronous events such as `UserPromptSubmit` default to 30 seconds; each handler may set its own `timeout`. Hull's Slice 02 contract uses a 60-second hook default. The 600-second project-shell default in [PR #494](https://github.com/tayoonabule/hull/pull/494) is a nearby precedent, but the hook default is an implementation choice.
- jcode observer hooks receive a JSON `JCODE_HOOK_PAYLOAD` environment variable, capped at 16 KB. `turn_start`, `turn_end`, session events and `post_tool` run detached; `pre_tool` can synchronously block with exit `2`; `post_tool_feedback` appends trimmed stdout to the tool result. The documented recorder appends each payload to JSONL, for example `echo "$JCODE_HOOK_PAYLOAD" >> ~/.local/state/jcode-events.jsonl`.
- Hull's six slice events should therefore define per-event input/output, blocking meaning, and whether outputs are transcript context or durable records. Do not treat a successful hook process as proof that its external effect was recorded.

## Sources

- Claude Code, [Hooks reference](https://code.claude.com/docs/en/hooks), checked 2026-10-25.
- jcode, [`docs/HOOKS.md`](https://github.com/1jehuang/jcode/blob/7b7e4ec7714641e43c188ad8b84ded73b95266f7/docs/HOOKS.md), pinned at `7b7e4ec7714641e43c188ad8b84ded73b95266f7`.
- Hull, [`missions/hull-v2/slices/02-hooks/SPEC.md`](../../missions/hull-v2/slices/02-hooks/SPEC.md) and [`GOAL-V2.md`](../../GOAL-V2.md#02-hooks).
