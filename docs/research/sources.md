# Source map and port boundaries

Checked **2026-10-21 UTC** for Hull slice 01. This is an implementation-source inventory, not the toolkit ADR or a claim that any source has passed Hull's acceptance tests. No source code was copied in this research change. Recommendations below are Hull judgments, with the inspected inputs linked beside them.

## 1. Source identity, currency and licence

| Source | Inspected version | Licence and use boundary |
| --- | --- | --- |
| [Zeron](https://github.com/zeronsh/zeron/tree/911ec56e412786f706f58b7d0bda5729c9d5d488) | `911ec56e412786f706f58b7d0bda5729c9d5d488`, committed 2026-10-19 18:04 UTC. Manifest version `0.2.114`. | [MIT, copyright 2026 Wing](https://github.com/zeronsh/zeron/blob/911ec56e412786f706f58b7d0bda5729c9d5d488/LICENSE). Own Rust code is a candidate for adaptation with notices. Assets and dependencies retain [separate notices](https://github.com/zeronsh/zeron/blob/911ec56e412786f706f58b7d0bda5729c9d5d488/THIRD_PARTY_NOTICES.md). |
| [Zed](https://github.com/zed-industries/zed/tree/92447a17cc008225c73619f1c3f0cdefc8ababf3) | `92447a17cc008225c73619f1c3f0cdefc8ababf3`, committed 2026-10-21 03:45 UTC. | Mixed licences, not a blanket permissive repository. Inspected [workspace](https://github.com/zed-industries/zed/blob/92447a17cc008225c73619f1c3f0cdefc8ababf3/crates/workspace/Cargo.toml) and [command_palette](https://github.com/zed-industries/zed/blob/92447a17cc008225c73619f1c3f0cdefc8ababf3/crates/command_palette/Cargo.toml) declare `GPL-3.0-or-later`. Study only under Hull's explicit no-copy rule. Do not describe those inspected crates as AGPL. |
| [GPUI within Zed](https://github.com/zed-industries/zed/tree/92447a17cc008225c73619f1c3f0cdefc8ababf3/crates/gpui) | Same Zed SHA. [Manifest](https://github.com/zed-industries/zed/blob/92447a17cc008225c73619f1c3f0cdefc8ababf3/crates/gpui/Cargo.toml) says `0.2.2`. | Apache-2.0, with its own [licence](https://github.com/zed-industries/zed/blob/92447a17cc008225c73619f1c3f0cdefc8ababf3/crates/gpui/LICENSE-APACHE). Eligible dependency, subject to the resolved dependency graph, not permission to import Zed app crates. |
| [jcode owner fork](https://github.com/tayoonabule/jcode/tree/9aad73a2ce973c0c9e3be575b6e77cad317b5055) | Remote fork `main` and local `origin/main` object `9aad73a2ce973c0c9e3be575b6e77cad317b5055`, committed 2026-10-20 17:25 UTC. Manifest `0.99.0`. | [MIT, copyright 2025 Jeremy Huang](https://github.com/tayoonabule/jcode/blob/9aad73a2ce973c0c9e3be575b6e77cad317b5055/LICENSE). Adapt isolated mechanisms, not the complete application. |
| [OpenRig owner fork, named openjig remotely](https://github.com/tayoonabule/openjig/tree/e69be7b8bd72daefda1cc638d7d0c30fba8b07d3) | Remote fork `main` and local `origin/main` object `e69be7b8bd72daefda1cc638d7d0c30fba8b07d3`, committed 2026-10-20 04:48 UTC. Local repository `/Users/light/Documents/GitHub/openrig`. | [Apache-2.0](https://github.com/tayoonabule/openjig/blob/e69be7b8bd72daefda1cc638d7d0c30fba8b07d3/LICENSE). Re-express selected TypeScript domain behavior in Rust with attribution. Do not assume every vendored skill has this licence. |
| Omnigel | Local sharing bundle `0.1.0`, prepared 2026-10-16, component `0.1.0`. | No component licence found in the supplied bundle. Root README expressly says packaging does not infer or add an open-source licence. **Conceptual study only, no code or prompt-text ports.** |
| Crews | Same bundle, component `0.2.1`. | Same unconfirmed rights boundary. Private source package, not established public OSS. **Conceptual study only.** |
| InstantSME | Same bundle, standalone snapshot 2026-10-16, wrapper `0.1.0`, upstream unversioned. | Same unconfirmed rights boundary. **Conceptual study only.** Wrapper version must not be called a protocol release. |
| [herdr owner fork](https://github.com/tayoonabule/herdr/tree/c1052751151471b1b026c22d916ee52b292fb6b1) | Local `/Users/light/Documents/GitHub/herdr`, `c1052751151471b1b026c22d916ee52b292fb6b1`, committed 2026-10-19 05:17 UTC. | [Apache-2.0](https://github.com/tayoonabule/herdr/blob/c1052751151471b1b026c22d916ee52b292fb6b1/LICENSE). Secondary lifecycle/terminal reference. Not a requirement to embed another runtime. |

### Fork and freshness cautions

Authenticated GitHub repository metadata identifies exactly three owner forks in the checked fork inventory: `tayoonabule/jcode` from `1jehuang/jcode`, `tayoonabule/openjig` from `mvschwarz/openrig`, and `tayoonabule/herdr` from `herdrdev/herdr`. Local directory names are not remote repository names. Herdr's default branch is `master`, the others `main`.

The local working checkouts are not the remote baselines. Initial inspection found local jcode HEAD `bbdca493d97f6473b71a248764d13bc9c9b803fb` (manifest `0.90.1`) and OpenRig HEAD `3ac28646a169e7afe0fc2f92053b352fe7010475`. GitHub returned 422 for both commit lookups. Those local-only commits cannot provide usable GitHub permalinks. The inventory therefore switched to the **remote owner-fork commits in the table**, re-inspected their key mechanisms with `git show <sha>:<path>`, and verified the remote trees. The local jcode test file and OpenRig jcode-session adapter also had uncommitted edits, which remain excluded. No source checkout was changed. Do not conflate a running executable version, local HEAD and remote fork HEAD.

Current upstream heads observed during this research were [jcode `28c701e`](https://github.com/1jehuang/jcode/commit/28c701ed7eb5315e18d1311fbae0f684c05225e7), committed 2026-10-21 03:35 UTC, and [OpenRig `eb2018f`](https://github.com/mvschwarz/openrig/commit/eb2018f7fc86c506acf7f796989f9bd8ca4f0f3c), committed 2026-10-21 04:21 UTC. These are currency markers, **not inspected port baselines**. Implementers should use the pinned owner-fork objects rather than assume local working files match them.

## 2. Zeron: take the native viewport, leave the cloud product

**Take:** separation of engine state from rendering, a bounded transcript view, stable row identity while streaming, a focused keyboard palette, and terminal/transcript panes. **Leave:** CRDT replication, Cloudflare rooms, account sync, mobile clients, agent installers and automatic harness updating. Those solve Zeron's multi-device control-plane problem, not Hull's local v1.

Inspected exact files at the Zeron SHA above:

| File | Mechanism worth adapting | Boundary |
| --- | --- | --- |
| [`crates/ui/src/state.rs`](https://github.com/zeronsh/zeron/blob/911ec56e412786f706f58b7d0bda5729c9d5d488/crates/ui/src/state.rs) | UI entity folds subscribed engine updates. Runtime-independent RPC calls after Tokio bootstrap. Bounded prepared-transcript cache. | Prefer a Hull domain-event boundary, not a renamed copy of Zeron's complete AppState. |
| [`crates/ui/src/transcript.rs`](https://github.com/zeronsh/zeron/blob/911ec56e412786f706f58b7d0bda5729c9d5d488/crates/ui/src/transcript.rs) | Block-granularity virtual rows, stable IDs, changed-entry caching and scroll anchoring. | Candidate for a narrowly extracted Rust adaptation after tracing its markdown and renderer dependencies. Do not import all visual effects. |
| [`crates/ui/src/shell/command_palette.rs`](https://github.com/zeronsh/zeron/blob/911ec56e412786f706f58b7d0bda5729c9d5d488/crates/ui/src/shell/command_palette.rs) | Focus restoration, selection by row identity and generation-tagged async search results. | Adapt action selection first. Workspace content search is not required for Hull's initial palette. |
| [`crates/engine/src/run_journal.rs`](https://github.com/zeronsh/zeron/blob/911ec56e412786f706f58b7d0bda5729c9d5d488/crates/engine/src/run_journal.rs) | Sequence-tagged replay and torn-tail handling. | Compare against jcode persistence. Do not ship two competing transcript authorities. |

**Important correction:** [ARCHITECTURE.md](https://github.com/zeronsh/zeron/blob/911ec56e412786f706f58b7d0bda5729c9d5d488/ARCHITECTURE.md) says GPUI is pinned to Zed. The actual [Cargo.toml](https://github.com/zeronsh/zeron/blob/911ec56e412786f706f58b7d0bda5729c9d5d488/Cargo.toml) pins `zeronsh/zui` at `361ff20b919fdfb80199ee6d9aed725300cb7d54` and `zeronsh/gpui-component` at `701ca97af7983bf85343d2d1d404ab528b18ec96`. The third-party notice lists an older component revision. The manifest governs actual dependency selection. The [zui GPUI manifest](https://github.com/zeronsh/zui/blob/361ff20b919fdfb80199ee6d9aed725300cb7d54/crates/gpui/Cargo.toml) declares Apache-2.0. Architecture must choose a compatible GPUI/component pair explicitly, not combine unrelated latest heads.

**Recommendation:** borrow the minimal viewport and incremental-list mechanisms, while retaining a Hull-owned local domain model. This is supported by Zeron's state/transcript split and the independently inspected [Zed workspace composition](https://github.com/zed-industries/zed/blob/92447a17cc008225c73619f1c3f0cdefc8ababf3/crates/workspace/src/workspace.rs). Neither source supplies measured Hull startup or frame-time evidence.

## 3. Zed and GPUI: study the application, depend on the framework

**Take as design knowledge:** typed actions, focus/key contexts, pane and dock composition, modal command discovery. **Leave:** editor buffers, language servers, collaboration, remote projects and all copied Zed application code.

Exact study addresses:

- [`crates/workspace/src/workspace.rs`](https://github.com/zed-industries/zed/blob/92447a17cc008225c73619f1c3f0cdefc8ababf3/crates/workspace/src/workspace.rs), `dock.rs`, `pane.rs`: workspace composition. GPL study only.
- [`crates/command_palette/src/command_palette.rs`](https://github.com/zed-industries/zed/blob/92447a17cc008225c73619f1c3f0cdefc8ababf3/crates/command_palette/src/command_palette.rs): picker/delegate separation, action discovery and query normalization. GPL study only, no direct translation.
- [`crates/gpui/src/action.rs`](https://github.com/zed-industries/zed/blob/92447a17cc008225c73619f1c3f0cdefc8ababf3/crates/gpui/src/action.rs), `key_dispatch.rs`, `keymap.rs`, `window.rs`, `test.rs`: framework entry points to investigate when implementing. Apache-2.0 framework dependency, not an app-shell source bundle.

**Recommendation:** implement Hull commands independently using the chosen framework's public action/focus APIs. The division is grounded in the inspected Zed crate manifests and the independently permissive Zeron palette implementation above. This research does not choose GPUI over Iced/Slint/egui. That comparison belongs in toolkit.md.

**UX reference provenance:** Mobbin MCP `search_screens`, query `Linear sidebar navigation`, returned [Linear screen fd1b4d88-f021-49a3-98af-4cd3a87e1d29](https://mobbin.com/screens/fd1b4d88-f021-49a3-98af-4cd3a87e1d29) on 2026-10-21. This is a visual-reference address, not an open-source implementation or a licence grant. Detailed UI recommendations and screenshot interpretation belong in the UI research documents, not this module inventory.

## 4. jcode: port the harness seams, not the application

**Take:** provider-normalized events, the bounded model/tool turn loop, cancellation, failover classification, session checkpoint/replay lessons and MCP process sharing. **Leave:** Ratatui views, subscription commerce, self-update, jcode swarm coordination, shell-specific launch plumbing and global `JCODE_HOME` assumptions. Hull should own one seat/work model rather than run OpenRig concepts alongside jcode's swarm model.

Exact candidate paths at the pinned owner-fork SHA:

| Source address, relative to jcode root | Intended adaptation |
| --- | --- |
| [`crates/jcode-app-core/src/agent/turn_loops.rs`](https://github.com/tayoonabule/jcode/blob/9aad73a2ce973c0c9e3be575b6e77cad317b5055/crates/jcode-app-core/src/agent/turn_loops.rs), `turn_execution.rs`, `streaming.rs`, `tools.rs` | Extract the model/tool cycle into a headless Hull seat executor. Explicitly remove prompt nudges, commerce branches and UI-printing dependencies. |
| [`crates/jcode-agent-runtime/src/lib.rs`](https://github.com/tayoonabule/jcode/blob/9aad73a2ce973c0c9e3be575b6e77cad317b5055/crates/jcode-agent-runtime/src/lib.rs) | Cancellation and soft-interrupt signals. Preserve lost-wakeup/racing-reset regression cases rather than simplifying away concurrency guarantees. |
| [`crates/jcode-provider-core/src/lib.rs`](https://github.com/tayoonabule/jcode/blob/9aad73a2ce973c0c9e3be575b6e77cad317b5055/crates/jcode-provider-core/src/lib.rs), `failover.rs`, `fallback_pick.rs`, `retry_after.rs`, `pricing.rs` | Provider trait and stream normalization, route selection, cooldown/error categories and usage accounting. Refresh model/pricing data separately, it is not timeless code. |
| [`crates/jcode-base/src/mcp/mod.rs`](https://github.com/tayoonabule/jcode/blob/9aad73a2ce973c0c9e3be575b6e77cad317b5055/crates/jcode-base/src/mcp/mod.rs), `manager.rs`, `pool.rs`, `client.rs`, `remote.rs`, `oauth.rs` | Study shared lifecycle and transport boundaries. Candidate adaptations, not proof of latest MCP conformance. The MCP feature study must choose current protocol/library support. |
| [`crates/jcode-base/src/session/persistence.rs`](https://github.com/tayoonabule/jcode/blob/9aad73a2ce973c0c9e3be575b6e77cad317b5055/crates/jcode-base/src/session/persistence.rs), `journal.rs` | Idempotent replay across snapshot/journal interruption and shutdown-save coordination. Feed those failure cases into Hull store tests. |
| [`crates/jcode-storage/src/session_lease.rs`](https://github.com/tayoonabule/jcode/blob/9aad73a2ce973c0c9e3be575b6e77cad317b5055/crates/jcode-storage/src/session_lease.rs) | Single-owner session lease behavior. Adapt identity/path ownership to Hull, do not share jcode's live storage. |

**Recommendation:** port small mechanisms with tests into Hull-owned executor/provider/store interfaces, not the original crate tree. The turn-loop code shows application coupling, while [Zeron's state/engine boundary](https://github.com/zeronsh/zeron/blob/911ec56e412786f706f58b7d0bda5729c9d5d488/crates/ui/src/state.rs) demonstrates an independent thin-viewport alternative. For persistence, compare jcode's replay deduplication with Zeron's sequence journal before selecting a single authoritative strategy. None of these files establishes Hull's restart behavior until exercised against Hull's real store.

## 5. OpenRig: port domain invariants into Rust

**Take:** durable seat identity distinct from its occupant, project/mission/slice relations, durable queue ownership and handoff, state transitions, and the typing/takeover guard. **Leave:** the TypeScript daemon, tmux as product architecture, HTTP-route duplication, gateway integrations, historical migration chains and mandatory process machinery for every task. Missions remain optional per GOAL.md.

Exact source candidates under `packages/daemon/src/domain/` at the OpenRig fork SHA:

| File | Rust behavior to preserve |
| --- | --- |
| [`seat-delivery-guard.ts`](https://github.com/tayoonabule/openjig/blob/e69be7b8bd72daefda1cc638d7d0c30fba8b07d3/packages/daemon/src/domain/seat-delivery-guard.ts) | Serialize automatic delivery and human takeover per seat. Bind delayed operations to the original occupant. Distinguish requested protection from effective protection and recover activation at startup. |
| [`queue-repository.ts`](https://github.com/tayoonabule/openjig/blob/e69be7b8bd72daefda1cc638d7d0c30fba8b07d3/packages/daemon/src/domain/queue-repository.ts), [`queue-transition-log.ts`](https://github.com/tayoonabule/openjig/blob/e69be7b8bd72daefda1cc638d7d0c30fba8b07d3/packages/daemon/src/domain/queue-transition-log.ts) | Ownership, handoff and typed transition history. Preserve distinction between worker closure and downstream acceptance, without importing every policy branch. |
| [`seat-lifecycle-service.ts`](https://github.com/tayoonabule/openjig/blob/e69be7b8bd72daefda1cc638d7d0c30fba8b07d3/packages/daemon/src/domain/seat-lifecycle-service.ts) | Resolve stable seat identity consistently and commit mutations with their audit events. Replace tmux/process probes with Hull's executor facts. |
| [`scope/types.ts`](https://github.com/tayoonabule/openjig/blob/e69be7b8bd72daefda1cc638d7d0c30fba8b07d3/packages/daemon/src/domain/scope/types.ts), `rigspec-schema.ts` | Source addresses for domain vocabulary and optional composition. Not schemas to import wholesale into Hull. |

Test addresses to translate with the relevant behavior: `packages/daemon/test/seat-delivery-guard.test.ts`, `seat-delivery-guard-correction.test.ts`, `queue-repository.test.ts`, `seat-lifecycle-service.test.ts`. The inventory does not claim those tests were run.

**Recommendation:** reimplement selected invariants in Rust with one transactional store and one delivery authority. OpenRig's guard/transition implementations supply the detailed cases. Independent support for stable state across disconnection comes from [herdr's lifecycle](https://github.com/tayoonabule/herdr/blob/c1052751151471b1b026c22d916ee52b292fb6b1/src/server/headless/lifecycle.rs) and [Zeron's replay journal](https://github.com/zeronsh/zeron/blob/911ec56e412786f706f58b7d0bda5729c9d5d488/crates/engine/src/run_journal.rs). Reusing concepts does not require retaining their terminal transports.

## 6. Omnigel, Crews and InstantSME: conceptual inputs only

Root: `/Users/light/Downloads/omnigel-sharing-bundle-0.1.0`. These are local source references because the supplied package is not established as a public OSS distribution. Paths below are exact, relative to that root. Do not invent public GitHub URLs for private package contents.

| Component | Files to study | Take | Leave |
| --- | --- | --- | --- |
| Omnigel | `packages/omnigel/docs/architecture.md`, `packages/omnigel/skills/omnigel/references/contracts.md`, `references/measurement.md`, `references/workforce.md` | Outcome contracts, evidence tied to an exact artifact, decisions within delegated authority, measured improvement instead of assumed savings. | Python helper implementation, prompt wording, complex qualification/optimization machinery before a working task loop exists. |
| Crews | `packages/crews/skills/crews/references/contracts.md`, `references/execution.md`, `scripts/crew_check.py` | Smallest useful team, disjoint write scopes, accountable integration, explicit acceptance distinct from submission. | Codex plugin/runtime packaging, fixed model names, spawn budgets copied as product policy, copying the checker. |
| InstantSME | `packages/instant-sme/skills/instant-sme/references/instant-sme-workflow.md`, `SKILL.md` | A formation step before project briefing, role-specific judgment, explicit limitations of simulated expertise. | Fictional credentials represented as evidence, large persona dossiers forced into every seat, copied protocol text. |

In the Omnigel and Crews rows, abbreviated `references/...` and `scripts/...` addresses continue from the component's `skills/<component>/` directory in that same row.

**Recommendation:** independently author a compact Hull seat-generation and assignment contract, preserving formation-before-briefing and evidence-backed integration as concepts. This draws on two distinct supplied contracts, Crews and InstantSME, with OpenRig's independently inspected durable seat model supplying the runtime boundary. They are not independent empirical validation of improved agent quality. Simulated expertise is not real user research. The lead accepted conceptual-only use on 2026-10-21 because the bundle supplies no confirmed licence grant.

Reproducibility anchors:

- `PROVENANCE.json` SHA-256: `ad088089471bb946001e92dc179f4f86f0ee286417e662229e49837f813b2803`.
- Standalone `instant-sme-workflow.md` SHA-256: `92ff5e56ba1927418fe73163bceefe5cb68b31af6ee59e42dd7d0c68c246fd2e`, matching the bundle's recorded protocol hash.
- `VALIDATION.json`, dated 2026-10-16, reports offline checks on Windows but explicitly no live agent exercise, no desktop discovery verification and no macOS/Linux install test. This is source-supplied evidence, not a Hull-run validation receipt.

## 7. Other owner fork: herdr

**Take as secondary reference:** background terminal ownership, attach/detach semantics, explicit separation of saved layout from live process survival. **Leave:** another terminal application, its marketplace, remote-machine product, UI framework and live self-handoff system unless Hull encounters that specific requirement.

Exact addresses: [`src/workspace.rs`](https://github.com/tayoonabule/herdr/blob/c1052751151471b1b026c22d916ee52b292fb6b1/src/workspace.rs), [`src/server/headless/lifecycle.rs`](https://github.com/tayoonabule/herdr/blob/c1052751151471b1b026c22d916ee52b292fb6b1/src/server/headless/lifecycle.rs), and the [README's session-state boundary](https://github.com/tayoonabule/herdr/blob/c1052751151471b1b026c22d916ee52b292fb6b1/README.md). Its README explicitly distinguishes restarting supported sessions from preserving original processes after a machine restart.

**Recommendation:** study rather than port herdr initially. Hull already has a harness source in jcode and domain invariants in OpenRig. The herdr README plus jcode persistence show why the acceptance test should require durable work recovery, not an impossible assertion that original processes survive a reboot.

## 8. Port acceptance and provenance handoff

Before any actual port, record in `docs/PROVENANCE.md`: upstream and owner-fork URL, exact commit/path, original copyright/licence, copied or translated scope, modifications and retained notice locations. For Apache material retain relevant upstream notices and identify modifications. Zeron assets and third-party code need their own licences. Do not treat its root MIT licence as covering fonts, icons or dependencies indiscriminately. Hull's own eventual public licence remains undecided.

Selected acceptance probes for later implementation, not completed tests:

1. **Harness/provider:** streamed output, a real tool call, cancellation and provider failure complete through Hull's seat interface without TUI output dependencies.
2. **Recovery:** interrupt checkpoint/replay at the write boundary, restart, and see one coherent transcript with no duplicate tool result or completed external effect replay.
3. **Takeover:** enable human control during an automatic delivery, prove no subsequent automatic input reaches that occupant, then explicitly hand back control and observe safe delivery.
4. **UI:** render a long actively streaming transcript, change seats, use the palette solely by keyboard, and verify focus restoration and stable selection with real app screenshots and timing evidence.

These probes follow the failure modes visible in jcode's persistence/cancellation code, OpenRig's guard and Zeron's row identity/search generations. They do not substitute for feature specs. This inventory verified source identities, licences and candidate module addresses only. It did not run or benchmark the source apps, resolve complete transitive licence graphs, copy implementation code or verify the current MCP protocol. Those are explicit follow-through tasks for the appropriate architecture and implementation slices.
