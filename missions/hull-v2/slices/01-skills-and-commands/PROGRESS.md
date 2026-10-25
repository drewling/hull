# Slice 01 progress

Step 1 implementation is ready for review. Reconciled from [research #492](../../../../docs/research/hull-v2-skills-and-commands.md) against main `79f9e576`. The ordered capability steps remain separate work. Same SOP and whole-capability PR sizes, no new gates.

## Next, in order

1. **Shared discovery and on-demand skill use. In progress, real-model proof blocked.**
   - Files: new `crates/runtime/src/skills.rs`, registered by `crates/runtime/src/lib.rs`; shared configuration in `crates/runtime/src/host_config.rs`, tool/schema registration in `crates/runtime/src/tools.rs` and `crates/runtime/src/tool_schema.rs`.
   - Build: one project-scoped registry for user/project metadata, deterministic precedence and diagnostics; explicit body/resource loading via `skill(name)`. Do not copy Jcode's eager loading or global imports while claiming metadata-first behavior. Preserve disabled model invocation and existing root checks without importing permission rules.
   - Deterministic evidence: registry tests cover precedence, project isolation, malformed/colliding entries, disabled model invocation, missing/unsafe resources, metadata and index bounds. A Runtime integration test confirms the prompt index is metadata-only, loads a body only after the tool call, rediscovers an edited skill on the next run, and leaves the earlier transcript artifact unchanged. Full `hull-runtime` tests and all-target clippy pass.
   - Real-model evidence is blocked: the one opt-in GPT-6 Luna CLI attempt failed with provider authentication failure. The shared `OPENAI_API_KEY` is invalid and no Anthropic key is available. Do not retry until a valid approved credential is supplied. No real-model invocation is claimed.
2. **Command parsing and built-in dispatch.**
   - Files: new `crates/runtime/src/commands.rs`, `crates/runtime/src/lib.rs`, `crates/runtime/src/cli.rs`, existing context types in `crates/core/src/context.rs` and existing compact/undo/model operations where they live when implementation begins.
   - Build: longest registered name, explicit trailing arguments, deterministic substitutions/checked file references and labelled prompt layer; distinct built-in dispatcher with documented collision winners. Reuse V1 operations and implement missing ones before advertising them. No implicit shell template execution.
   - Done check: `/name args` loads the same registry entry as the model tool; a custom command expands positional/full arguments and a file reference without altering original text. Missing arguments/files, overlapping names and built-in conflicts have honest results. `/clear` preserves durable history and `/init` does not overwrite silently.
3. **App and CLI discovery as one capability.**
   - Files: `crates/runtime/src/cli.rs`, `crates/app/src/runtime_data/bootstrap.rs`, `crates/app/src/runtime_data/new_work.rs`, `crates/app/src/palette.rs`, `crates/app/src/shell/palette_interactions.rs`, `palette_rows.rs` and `palette_rendering.rs` in that same shell directory. Put new composer/slash rendering in a focused module, not more shell plumbing.
   - Build: source/description/filtering, keyboard invocation and empty/error states backed by the Runtime registry, not a second app registry. Follow existing theme and reference patterns.
   - Done check: invoke a skill and custom command through real app and CLI, observe the same source/expansion and handle a failed load by keyboard. Capture populated/empty/error states and follow the existing designer/reviewer process. Reuse worthwhile checks, with a tiny real cheap-model call per AGENTS.md for model paths.

## Acceptance gaps

All SPEC proof boxes remain unchecked. The real tiny skill invocation is blocked on a valid provider credential. Command parsing/dispatch and app/CLI discovery are the next ordered steps and are not part of this implementation. Research establishes useful patterns, not vendor-wide compatibility. Plugin/account/managed discovery and automatic relevance selection are outside this first slice. Do not move unfinished V1 operations here or mark them complete without evidence.
