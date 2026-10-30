# Foundation interfaces

The Rust source defines concrete signatures. This index replaces the foundation's dated implementation checkpoints and illustrative SDK declarations, not the durability contracts or slice acceptance evidence.

| Boundary | Start here | Contract |
| --- | --- | --- |
| Domain values | [Core](../../crates/core/README.md) | Typed identity, scope, messages and provider-native tool correlation |
| Persistence | [Store](../../crates/store/README.md) | Atomic commands, queue handoff, recovery and late settlement |
| Provider transport | [Providers](../../crates/providers/README.md) | Immutable attempts, normalized streams, fallback and keyed usage |
| MCP transport | [MCP](../../crates/mcp/README.md) | Isolated sessions, durable dispatch broker and uncertain outcomes |
| Execution | [Runtime](../../crates/runtime/README.md) | One harness, host bootstrap, cancellation and public projections |
| Desktop | [App](../../crates/app/README.md) | Rendering, input and presentation state |
| Speech | [Voice](../../crates/voice/README.md) | Local transcription behind the core seam |

## Cross-crate contracts

- [Durability and events](durability-and-events.md) owns transaction, filesystem reconciliation, effect settlement and cursor rules.
- [Domain](domain.md) owns task, obligation, seat and scope meaning. Queue completion is not task acceptance.
- [Autonomy](autonomy.md) owns the single-switch policy. Transport callbacks and owner fences protect dispatch and replay, not per-action approval.
- [Seat view](seat-view-ui.md) and [Terminal](terminal.md) own control, held delivery, transcript and process-view boundaries.
- [Decision runtime](decision-runtime.md), [Routine scheduler](routine-scheduler.md), [User model](user-model.md) and [Voice](voice.md) own their feature contracts.

## Runtime instruction scope (planned)

Slice 10 currently loads only project-root instructions. The following is the contract for nested working directories, not a claim that they are implemented.

- A seat's effective working directory is an explicit Runtime-owned project-relative directory, defaulting to the registered project root. Resolve it under that root and reject missing, non-directory, escaping or unsafe paths. Never infer a durable directory change from a shell command's `cd`: shell processes may be transient. A real directory change must use an explicit Runtime operation, respect the active owner fence, and take effect at the next model dispatch; an in-flight request keeps its original snapshot.
- For each directory from root through the effective directory, choose `AGENTS.md` if present, otherwise `CLAUDE.md`; do not load both in the same directory. Missing files are skipped. Do not scan siblings or descendants, load third-party global configuration, or follow a source outside the project. The existing Hull data-directory global `AGENTS.md` remains separate.
- Keep the existing base and seat layers, then global instructions, then project files from root to the effective directory, followed by the existing skill and environment layers. More specific project instructions take precedence over conflicting broader project instructions, but cannot override Runtime safety, ownership or project boundaries. Include the effective directory in environment metadata. Rebuild this same projection for the next dispatch after an explicit directory change and after restart; do not append obsolete directory instructions to the new prompt.
- Apply the existing 1 MiB maximum per source file, regular-file and safe-open checks, and the combined 32 KiB visible instruction budget across seat, global and all selected project files. Preserve UTF-8 boundaries, disclose every truncated layer using the existing warning path, and reject unsafe, unreadable, invalid or oversized sources rather than silently treating them as absent. A rejected directory change leaves the previous effective directory and draft intact.
- `/context` and the App prompt preview use the same effective directory and ordered projection as generation, identifying each selected source and its scope, actual retained text and truncation or errors. Preview must not call a provider automatically or mutate the directory. An explicit count action follows the separate opt-in contract below. After a change, preview the next-dispatch state and clearly distinguish any already in-flight snapshot. Preserve the existing disclosure that tool schemas and exact token counts are unavailable locally.
- Test root fallback and nested precedence, siblings and symlink escape, each size limit and UTF-8 truncation, preview/generation parity, explicit changes during a run, rejection without lost drafts, and restart. Native and real-model proof remains subject to the Slice 10 acceptance contract.

Reference behavior, checked 2026-10-30: [Codex](https://developers.openai.com/codex/guides/agents-md) orders instructions root to working directory; [Claude Code](https://code.claude.com/docs/en/memory) documents project and nested instruction loading; [Zed](https://zed.dev/docs/ai/instructions) documents its own project-file selection and personal/project precedence. Zed's `crates/agent/src/templates.rs` and `templates/system_prompt.hbs` also show personal instructions before project rules. Hull's explicit directory change and file-selection rules above are its own contract, not a claim that all three tools behave identically.

## Provider token count for prompt preview (planned)

A preview is local by default. Only an explicit **Count with provider** action for the currently selected provider, model and route permits one count request. Explain before sending that the previewed prompt and applicable request context leave the device for that provider. Never count on opening, editing, refresh, restore or retry automatically. A cache hit may be shown without a request, but a fresh request needs an explicit action. Do not start generation, create a conversation or write task state as a side effect.

Use the same immutable next-dispatch snapshot and provider serialization as generation: the previewed instruction layers in order, plus the actual messages, tools and other request fields that affect the count if available and supported. Make the scope visible. If the preview represents only instruction layers, label the result as an instruction-snapshot count, not the full next-turn count. Do not invent per-layer counts from a provider total or issue hidden additional requests. If a field, hosted context, model, credential or selected route cannot be represented faithfully, show unavailable or explicitly identify the partial scope instead of implying exact parity. Never send API keys in the body or logs.

Cache only successful results locally, keyed by a cryptographic hash of the complete canonical serialized count input, provider, model, API/route identity and relevant options. Do not persist prompt content or credentials for caching. Invalidate on any material change, including instruction files, cwd, model, tool schemas, conversation or route. A late response for an old snapshot must not replace the current result. Bound the cache and clear it with the session; never share across accounts. Show provider-counted total and scope, count time and stale status, or unavailable with a short reason and explicit retry. Distinguish provider estimates from billed usage and from local estimates. A rate limit, auth error, unsupported input or network error preserves the preview and never triggers automatic retry.

Provider facts checked 2026-10-30: [Anthropic Messages token counting](https://platform.claude.com/docs/en/build-with-claude/token-counting) provides `POST /v1/messages/count_tokens`, free with separate tier-based limits (Start 5,000, Build 10,000, Scale 20,000 requests/minute at check time). Its result is an estimate and some server tools, MCP connector and URL/file-sourced media cannot be counted. [OpenAI input token count](https://developers.openai.com/api/docs/guides/token-counting) provides `POST /v1/responses/input_tokens` for supported Responses API inputs, including instructions, messages and tool definitions. The checked OpenAI endpoint documentation does not specify a count-call price or endpoint-specific limit: present cost and limits as unknown, not free or unlimited. Endpoint documentation does not establish support for every OAuth/subscription route or model, so capability-check the actual configured route and report unsupported instead of substituting credentials or providers.

Test no automatic network calls, explicit consent and same-snapshot serialization, cache isolation/invalidation, stale responses, unsupported/partial input, rate-limit and auth failures. Do not claim the count proves actual billed usage or the provider's subsequent generation context.

A source map is not proof of feature acceptance. Current slice SPEC and PROGRESS files record remaining work. Historical foundation verification remains in [the QA record](../qa/foundation-acceptance.md), with its original dates and limitations.
