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
3. **App and CLI discovery as one capability. App palette discovery implemented in this PR; end-to-end proof pending.**
   - Files: `crates/runtime/src/cli.rs`, `crates/app/src/runtime_data/bootstrap.rs`, `crates/app/src/runtime_data/new_work.rs`, `crates/app/src/palette.rs`, `crates/app/src/shell/palette_interactions.rs`, `palette_rows.rs` and `palette_rendering.rs` in that same shell directory.
   - Built so far: the command palette reads custom-command and skill entries from the shared Runtime registry, shows source, description and collision information, filters slash queries, and opens New Work with the selected command and typed arguments. Submitting loads the expansion asynchronously and preserves the expanded instruction and original request as separate message layers. Editing the ask clears the cached expansion. Load failures are shown in the composer.
   - Remaining: demonstrate keyboard discovery plus empty and failed-load recovery in the running app, and complete the real app/CLI invocation proof against the same fixture. This PR does not claim the whole step or slice is complete.

## Acceptance gaps

All SPEC proof boxes remain unchecked. Step 1 deterministic Runtime evidence is complete, but its real-model invocation is blocked on a valid approved provider credential. Step 2 has Runtime command discovery, parsing and CLI foundations; built-in operation dispatch and complete acceptance evidence remain. Step 3 app palette discovery, source/description display, keyboard selection and New Work expansion are implemented in the current PR, but running-app empty/error recovery and the app-plus-CLI proof remain open. No capability is marked complete without evidence. Research establishes useful patterns, not vendor-wide compatibility. Plugin/account/managed discovery and automatic relevance selection are outside this first slice.
