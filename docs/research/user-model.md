# User model: compact beliefs grounded in decisions

Research date: 2026-10-21 UTC. Scope: GOAL.md requirement 8 and the proposed-answer part of requirement 9. Implement in slice 06 after the decision inbox provides genuine behavioral evidence. Away-mode execution policy remains a separate slice 07 concern.

## Finding

Keep a bounded, versioned model of the user's priorities, tradeoffs, taste, communication and risk posture. Rewrite it from attributable decisions and corrections, with supporting episodes retrievable separately. Do not append every preference to a growing instruction file. LangMem's profile/episode distinction [L1], Letta's current memory rewrite workflow [T1] and Graphiti's temporal provenance [G1] provide complementary evidence for this proposal. None proves the harder claim that an agent can reliably decide as this particular user would. That needs held-out behavioral evaluation.

## Current open-source shortlist

| Example | Inspected revision and date | Useful pattern | Limits and licence |
| --- | --- | --- | --- |
| LangMem | `48e3c11f5bb527282c7d5339c6a87a0b35abccfc`, 2026-10-02 | [Concepts][L1] distinguish one current profile from an expanding collection, and distinguish semantic, episodic and procedural memory. [User profile guide][L2] uses a schema and updates the existing profile. | MIT. Port the pattern into Rust, not its Python/LangGraph deployment. A generic fact profile alone is not the deep user model in GOAL.md. |
| Letta Code | `c25f091d0fce1f032e5cdf67ce131d5b474e6576`, 2026-10-21 | [Current README][T1] and [memory documentation][T2] describe editable, git-backed memory and background consolidation. | Apache-2.0, verified from the current repository licence. Study versioned rewrites and inspection, not the whole Node runtime, cloud service or arbitrary self-modification. The old `letta-ai/letta` main branch now points to this implementation and archives the V1 server. |
| Graphiti | `8e320f880e7d169a907dbf2a7ac4188586c03b55`, 2026-10-21 | [Primary overview][G1] models episodes as provenance and facts with validity windows, including supersession as knowledge changes. | Apache-2.0. Take temporal attribution, not a graph server/ontology as a v1 dependency. Evolving facts are not automatically inferred values or trustworthy action permissions. |

Dates are commit dates. Hosted docs were retrieved 2026-10-21 and may change independently. Context7 `/langchain-ai/langmem` confirmed structured profile updates and hot-path/background separation on the research date. Direct primary-source reads were used after search engines returned rate-limit/CAPTCHA/access-denied errors. This is a bounded shortlist, not an exhaustive ranking or an empirical accuracy comparison.

## Local source map

jcode owner-fork baseline: [`9aad73a2ce973c0c9e3be575b6e77cad317b5055`](https://github.com/tayoonabule/jcode/tree/9aad73a2ce973c0c9e3be575b6e77cad317b5055), MIT, inspected 2026-10-21.

- `crates/jcode-memory-types/src/lib.rs`: `TrustLevel` distinguishes explicit statement, observed behavior and agent inference. `MemoryEntry` includes source, timestamps, active/superseded status, reinforcement provenance and confidence. These are useful attribution fields, not evidence that confidence is calibrated or that access count indicates truth.
- `crates/jcode-base/src/memory_agent.rs`: recall and optional extraction are separated, use bounded channels, and extraction failure does not block recall. Transcript extraction deliberately omits provider reasoning. Preserve that separation, but do not adopt the provider-specific recall coordinator as Hull's user model.
- `crates/jcode-base/src/memory_prompt.rs` and `memory_rerank.rs` are follow-up seam candidates, not reviewed implementations in this pass. Read and test before choosing any retrieval algorithm.

OpenRig owner-fork baseline, published as `openjig`: [`e69be7b8bd72daefda1cc638d7d0c30fba8b07d3`](https://github.com/tayoonabule/openjig/tree/e69be7b8bd72daefda1cc638d7d0c30fba8b07d3), Apache-2.0. [`packages/daemon/src/domain/queue-transition-log.ts`](https://github.com/tayoonabule/openjig/blob/e69be7b8bd72daefda1cc638d7d0c30fba8b07d3/packages/daemon/src/domain/queue-transition-log.ts) provides the typed actor/time/transition trail that can ground decision episodes. Authoritative behavioral evidence must come from actual user answer/correction events, not from an agent's narrative that the user agreed.

## Recommended minimal model and learning loop

These are original Hull proposals. Exact Rust types and limits belong to slice 02/06.

1. **Separate evidence from belief.** Retain decision episodes containing situation, available alternatives, selected answer, observed correction, user-stated reason if supplied, scope, source and time. Store only concise rationale grounded in observable/user-provided evidence, never hidden chain-of-thought. Derive a compact current model covering priorities, tradeoffs, risk posture, taste and communication. Basis: LangMem's profile/episode distinction [L1]/[L2] and Graphiti's episode provenance [G1].
2. **Model context and uncertainty, not personality labels.** A belief describes the conditions where a tradeoff applies, its evidence and counterevidence, and what would change it. For example, preferring speed for reversible internal experiments must not become permission for irreversible external actions. Explicit current corrections outrank older inference. Basis: temporal supersession in [G1], inspectable rewrites in [T1]/[T2], and jcode's local trust/supersession metadata.
3. **Rewrite rather than grow.** A background pass reads a bounded new-evidence window plus the current version, proposes a replacement, validates its schema/size and commits atomically against that version. Keep revision history and evidence pointers outside the prompt. Contradictions must be narrowed, superseded or left uncertain, not silently accumulated. On failure retain the prior valid model. Basis: LangMem's in-place profile updates [L2] and Letta's versioned/consolidated memory [T1]/[T2]. This is not a recommendation to require Git as Hull's runtime database.
4. **Learn primarily from actual choices and overrides.** Inbox acceptance, edited answers, rejected proposals and takeover corrections produce attributable signals. Repeated agent suggestions, silence and repeated imports of the same conversation are not independent user endorsements. Record confidence as an evidence-backed estimate and calibrate it against held-out decisions before using it for autonomy. Basis: separate episodes/current profile in [L1], provenance and time in [G1], plus GOAL.md's behavioral requirement. None of these sources supplies a validated confidence threshold for Hull.
5. **Warm-start without importing authority.** Accept user-selected chat exports, documents and connector reads through an explicit import manifest recording source identity, date, permissions, scope and deduplication key. Preview extracted candidate beliefs and provenance. Treat old, third-party and quoted text as lower-authority evidence, not instructions. Support correction, forgetting and source removal that invalidates affected beliefs and rebuilds derived material. Basis: LangMem's schema-bounded profiles [L2] and Graphiti's source-linked episodes [G1]. This defines a capability, not authorization to read the owner's private sources during research.
6. **Keep permission policy separate.** The user model can propose the answer and explain its evidence. It cannot expand connector access, override current user intent, relax hard limits or turn a low-confidence guess into consent. Automatic answers require the current action to be within explicit authority and the model's evaluated scope. Basis: jcode's explicit-versus-inferred trust distinction and the inspectable, revisable memory patterns in [T1]/[T2], applied to GOAL.md's away-mode hard boundaries. A model's self-reported confidence is not sufficient authorization.

## Mobbin evidence and UI implications

Both screenshots were obtained through Mobbin MCP, downloaded and visually inspected on 2026-10-21. These are references only, not redistributable app assets or OSS implementations.

- [ChatGPT personalization][M1]: editable "About you" fields are separated from a Memory section with a Manage action and distinct saved-memory/chat-history toggles. Take the separation of direct user edits from derived/remembered material. Do not mistake static fields for a continuously refined user model.
- [ChatGPT memory deletion confirmation][M2]: the destructive dialog names the exact memory and its future impact, with separate Cancel and Delete actions. Take scoped forgetting and explicit consequences. The screenshot does not establish deletion propagation to source history, embeddings or backups, so Hull must define and verify that behavior itself.

Together with LangMem's user-editable profile rationale [L1] and Letta's inspectable memory [T2], these support a compact "What Hull understands" view with evidence, corrections, source scope and learning controls. The main decision inbox should show the proposed answer, short evidence-based explanation and uncertainty, with one-tap acceptance or edit. This is an interaction recommendation, not a claim of keyboard/accessibility testing.

## Acceptance and evaluation in slice 06

- Seed from selected fictional or consented exports. Re-import them and verify no duplicate confidence gains. Remove one source and verify dependent beliefs, retrieval indexes and prompt material are removed or rebuilt according to the defined retention policy.
- Learn a recurring tradeoff from decisions, then test an unseen but related scenario. Compare against both a no-user-model baseline and a simple preference-list baseline. Use temporal holdouts so the answer is not leaked into the model.
- Measure proposed-answer agreement, correction/override rate, calibration and abstention, segmented by scope and risk class. Define the go/no-go threshold before enabling automatic answers. No numeric target is established by the sources in this pass.
- Inject an explicit correction that conflicts with an older belief. Verify the next proposed answer reflects the correction, retains appropriate provenance and does not resurrect the superseded belief after restart.
- Feed duplicate events, simultaneous refinements, prompt injection in an imported document, a quoted third-party preference and an extraction failure. Verify no authority promotion, stale-version overwrite or blockage of normal work.
- Repeatedly refine across a growing evidence history and verify the active model remains within its configured token/size budget without discarding the evidence links needed to explain decisions.
- Verify the current user instruction and hard action policy win even when the inferred model strongly predicts another answer. Forgetting and disabling learning must have observable effect, not only change a settings label.

## Limits and phase boundary

No personal data was imported, no inference about the actual owner was made, and no prediction benchmark was run. These references establish implementable memory mechanics, not human-equivalent judgment. Slice 03 should provide only general durable IDs/events/storage, not scaffold the user-model subsystem early. Slice 06 must prove the behavioral outcome before slice 07 relies on it for expanded autonomy. All later copied or adapted permissive code needs attribution in `docs/PROVENANCE.md`; no source was copied here.

[O1]: https://github.com/tayoonabule/openjig/blob/e69be7b8bd72daefda1cc638d7d0c30fba8b07d3/packages/daemon/src/domain/queue-transition-log.ts "OpenRig owner fork, pinned remote baseline; Apache-2.0"
[J1]: https://github.com/tayoonabule/jcode/blob/9aad73a2ce973c0c9e3be575b6e77cad317b5055/crates/jcode-memory-types/src/lib.rs "jcode owner fork, pinned remote baseline; MIT"
[L1]: https://github.com/langchain-ai/langmem/blob/48e3c11f5bb527282c7d5339c6a87a0b35abccfc/docs/docs/concepts/conceptual_guide.md "LangMem concepts, MIT"
[L2]: https://github.com/langchain-ai/langmem/blob/48e3c11f5bb527282c7d5339c6a87a0b35abccfc/docs/docs/guides/manage_user_profile.md "LangMem structured profile guide"
[T1]: https://github.com/letta-ai/letta-code/blob/c25f091d0fce1f032e5cdf67ce131d5b474e6576/README.md "Current Letta Code source, Apache-2.0"
[T2]: https://docs.letta.com/letta-code/memory "Letta memory and dreaming, retrieved 2026-10-21"
[G1]: https://github.com/getzep/graphiti/blob/8e320f880e7d169a907dbf2a7ac4188586c03b55/README.md "Graphiti temporal provenance, Apache-2.0"
[M1]: https://mobbin.com/screens/87187ade-b0ee-4a89-9cd9-6b696bd0451f "ChatGPT personalization, reviewed 2026-10-21"
[M2]: https://mobbin.com/screens/dd9efafc-19e8-4f22-a3da-f2b3b0ec7a71 "ChatGPT memory deletion confirmation, reviewed 2026-10-21"
