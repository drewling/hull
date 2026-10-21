# Providers and fallback

Checked 2026-10-21 UTC for GOAL.md requirement 3. Research input, not an architecture ADR. Source `main` is not evidence of a published stable crate. No provider calls, prices or performance were tested.

## Current OSS examples

| Example and checked revision | Evidence and licence | Take / leave |
|---|---|---|
| [Rig](https://github.com/0xPlaygrounds/rig/tree/65aec1ffd8d3545596cdbce15962a2724dbeac74), commit 2026-10-21 | [README](https://github.com/0xPlaygrounds/rig/blob/65aec1ffd8d3545596cdbce15962a2724dbeac74/README.md), MIT | Provider-neutral messages, tools and streaming across multiple providers. Study interfaces, do not import its Bevy/plugin harness into Hull. |
| [Goose](https://github.com/aaif-goose/goose/tree/7143dddf732be1b259f2fde83f225b44d10caf71), commit 2026-10-21 | [README](https://github.com/aaif-goose/goose/blob/7143dddf732be1b259f2fde83f225b44d10caf71/README.md), Apache-2.0 | Real agent integration across providers and MCP. Do not inherit another app's architecture. |
| [jcode upstream](https://github.com/1jehuang/jcode) and [Tayo's fork](https://github.com/tayoonabule/jcode), local fork checkout commit `bbdca493d97f6473b71a248764d13bc9c9b803fb` inspected 2026-10-21. This commit was not found in the fork's GitHub remote on that date, so the commit reference is local-only. | Local `crates/jcode-provider-core/src/`, root `LICENSE`, MIT | Port pure routing, retry and wire-adapter tests. Its interactive fallback proposal is not Hull's unattended fallback policy. |

Local references below are relative to `/Users/light/Documents/GitHub/jcode` at that exact revision. `fallback_pick.rs:1-8` explicitly describes offering a one-key switch and resending the turn. `:37-50` carries credential-failure exclusion and `:93` starts fallback selection. `failover.rs:33-48` separates retry from marking a provider unavailable. `retry_after.rs:21-44,110` parses server delays and chooses backoff. `auth_mode.rs:1-35,93-100` explains why credential mode must be structured rather than inferred from a model string. `pricing.rs:32,148,281` contains pricing helpers, not a verified current price feed.

## Recommendation

**Inference from Rig's neutral contracts and jcode's tested routing separation:** keep a small Hull provider interface with streamed text/reasoning/tool-call/usage events, capability metadata, cancellation and typed errors. Port adapters into that interface rather than adding a second agent framework. Goose provides an independent deployed-agent reference for this approach. Candidate coverage should be compared explicitly with jcode's live provider catalog during foundation, including Anthropic, OpenAI, Gemini, OpenRouter and local/OpenAI-compatible endpoints. Do not promise that compatible endpoints have identical tool schemas or usage accounting.

**Hull policy, informed by jcode's fallback and credential logic plus Rig's provider interface:** store a primary route per seat, optional task-type override, and an ordered approved fallback list. A route includes provider, endpoint, model and credential identity. Retry transient transport/429/5xx failures with bounded attempts, validated `Retry-After`, jitter and an overall deadline. Quarantine broken credentials across sibling models. Do not retry malformed requests or invent a new credential. Require capability and data-sharing compatibility before crossing providers. Exhaustion becomes a durable blocked state with an actionable explanation, not an endless retry.

Persist request/attempt IDs and completed tool results. A provider retry may repeat generation, never blindly replay a tool effect. If a stream dies after an external effect, reconcile that effect before regenerating. A fallback must not silently widen spending or disclosure authority. This is a Hull correctness requirement, not a guarantee supplied by the libraries.

Track actual token usage, cache usage, route and price-catalog version per attempt, aggregated by seat, project and optional mission. Keep estimated versus reported costs separate and unknown usage visibly unknown. A subscription is not automatically a zero-cost API route. Historical cost must not change when the catalog updates. Do not carry jcode's current price literals forward as facts.

## UI evidence

[AirOps API Providers](https://mobbin.com/screens/f7c05f7c-f613-47f2-886e-db90b2443c60), Mobbin searched and high-resolution image inspected 2026-10-21: provider rows each have a Configure action, with API Providers separate from MCP Connectors and Secrets. Adopt the separation, not the branding. Hull adds authenticated/failed/cooling-down state, primary/fallback role, and last failover reason. Those added states are requirements, not observations of this screen. Mobbin is visual reference only, not an OSS/code licence.

## Foundation proof targets and unknowns

- Inject 429, expired credentials, outage, invalid request and mid-stream disconnect. Check bounded failover and no duplicate effects.
- Restart between usage write and task completion. Seat and mission totals must not double count.
- Assert fallback cannot violate a seat's capabilities, approved endpoints or action authority.
- Resolve latest stable crate versions and actual provider coverage in slice 02/03. This investigation inspected source, not live accounts or subscription eligibility.
