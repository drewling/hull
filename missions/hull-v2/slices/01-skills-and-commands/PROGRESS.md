# Slice 01 progress

Step 1 implementation is ready for review. Reconciled from [research #492](../../../../docs/research/hull-v2-skills-and-commands.md) against main `79f9e576`. The ordered capability steps remain separate work. Same SOP and whole-capability PR sizes, no new gates.

## Next, in order

1. **Shared discovery and on-demand skill use. In progress, real-model proof blocked.**
   - Files: new `crates/runtime/src/skills.rs`, registered by `crates/runtime/src/lib.rs`; shared configuration in `crates/runtime/src/host_config.rs`, tool/schema registration in `crates/runtime/src/tools.rs` and `crates/runtime/src/tool_schema.rs`.
   - Build: one project-scoped registry for user/project metadata, deterministic precedence and diagnostics; explicit body/resource loading via `skill(name)`. Do not copy Jcode's eager loading or global imports while claiming metadata-first behavior. Preserve disabled model invocation and existing root checks without importing permission rules.
   - Deterministic evidence: registry tests cover precedence, project isolation, malformed/colliding entries, disabled model invocation, missing/unsafe resources, metadata and index bounds. A Runtime integration test confirms the prompt index is metadata-only, loads a body only after the tool call, rediscovers an edited skill on the next run, and leaves the earlier transcript artifact unchanged. Full `hull-runtime` tests and all-target clippy pass.
   - Real-model evidence is blocked: the one opt-in GPT-6 Luna CLI attempt failed with provider authentication failure. The shared `OPENAI_API_KEY` is invalid and no Anthropic key is available. Do not retry until a valid approved credential is supplied. No real-model invocation is claimed.
2. **Command registry and CLI invocation. Runtime/CLI foundation in progress.**
   - Files: new `crates/runtime/src/commands.rs`, `crates/runtime/src/lib.rs`, and `crates/runtime/src/cli.rs`.
   - Built so far: shared project-scoped command/skill registry; custom command and skill slash parsing, longest-name matching, deterministic argument expansion, bounded optional descriptions, checked `@file` expansion, built-in/custom/skill collision precedence, and CLI seat-send message layering that preserves original text.
   - Remaining here: map built-in entries to their existing operations and complete the command parsing proof after app discovery joins the shared registry. No shell execution is performed.
   - Done check: `/name args` loads the same registry entry as the model tool; custom commands expand positional/full arguments and checked context without changing original text. Missing arguments/files, overlapping names and built-in conflicts have honest results. `/clear` preserves durable history and `/init` does not overwrite silently.
3. **App and CLI discovery as one capability.**
   - Files: `crates/runtime/src/cli.rs`, `crates/app/src/runtime_data/bootstrap.rs`, `crates/app/src/runtime_data/new_work.rs`, `crates/app/src/palette.rs`, `crates/app/src/shell/palette_interactions.rs`, `palette_rows.rs` and `palette_rendering.rs` in that same shell directory. Put new composer/slash rendering in a focused module, not more shell plumbing.
   - Build: source/description/filtering, keyboard invocation and empty/error states backed by the Runtime registry, not a second app registry. Follow existing theme and reference patterns.
   - Done check: invoke a skill and custom command through real app and CLI, observe the same source/expansion and handle a failed load by keyboard. Capture populated/empty/error states and follow the existing designer/reviewer process. Reuse worthwhile checks, with a tiny real cheap-model call per AGENTS.md for model paths.

## Acceptance gaps

All SPEC proof boxes remain unchecked. Step 2 has a Runtime/CLI foundation in progress; built-in operation dispatch and app discovery/invocation are not complete. Step 3 is the next app integration step. The real tiny skill invocation remains blocked on a valid provider credential. Research establishes useful patterns, not vendor-wide compatibility. Plugin/account/managed discovery and automatic relevance selection are outside this first slice. Do not mark the slice complete without evidence.
