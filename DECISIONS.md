# Decisions

Calls made without asking the owner, newest first. Each entry: date, decision, reasoning, and whether the owner should revisit it (`REVISIT`).

## 2026-10-23 Wave 1 fullscreen title strip is a Known-limit until T2 (main.lead accepted)

Keep the app-owned titlebar row visible in fullscreen with its 12pt leading inset. On the current GPUI 0.2.2 path, macOS draws the fullscreen title strip over that app row; the menu bar is visible in the accepted owner configuration, and the app cannot control that system-owned strip. Record Wave 1 check 5 as Known-limit, not Pass. Revisit native drag/zoom and fullscreen titlebar behavior with T2's app-owned titlebar migration to the owner-selected `gpui-pre` 0.3.9 API. Do not hide the row or claim this limitation is fixed before T2.

## 2026-10-23 Owner conventions and committed implementation policy (accepted)

The owner's latest direction supersedes older process rules below. [CONVENTIONS](docs/CONVENTIONS.md) defines naming and clean-as-you-go review: every PR removes dead code, stale tests and unused fixtures in the touched area while retaining real product coverage. No new process CI checks are required.

README contains one Inspired by list. Per-PR learned-from citations and per-item PROVENANCE steps are removed. Existing research is historical evidence, not a mandatory reporting ledger. Copied MIT/Apache code retains its required licence, copyright and applicable NOTICE text once, mechanically, with the source or distribution. Existing legal notices are preserved.

Specs and plans commit to selected implementations. Toolkit alternatives, timebox-then-drop and fallback implementation clauses are withdrawn. Fix the chosen path. This does not remove approved provider failover or typed product failure behavior.

Use latest stable dependencies, the owner-selected `gpui-pre` and `gpui-kit` 0.8.0 family, and one Rust 1.99 toolchain (current pin 1.99.1). Older 1.88 support and stable-GPUI-0.2.2 policy are superseded. Manifest and lockfile integration belongs to dependency owners and is not claimed complete by this docs change. REVISIT: none.

## 2026-10-22 Slice 05 W2a explicit User acceptance (main.lead accepted)

For v1 of work acceptance, only an explicit `Actor::User` action may accept work. main.lead accepted this policy at 23:47 UTC. An owning seat, a valid owner fence, completed run or obligation, attached evidence, and authored prose do not grant acceptance authority. Reject seat or system acceptance rather than treating task ownership as permission to self-accept.

Acceptance is a separate durable review observation. It must remain possible after an obligation completes and its owner lease is released, without reviving or closing an obligation. Store validates the expected work revision and task-bound evidence and atomically records acceptance, event and receipt. Exact command replay returns its original receipt. These are W2a implementation requirements, not a passing implementation claim. Plan item: `05-doing-the-work/W2a`.

REVISIT: delegated reviewer acceptance requires a separately accepted authority contract with persisted delegation, scope and revocation checks. Do not infer it from an owner fence or add delegated acceptance in W2a v1.

## 2026-10-22 Slice 06 M0 decisions D1 to D8 (main.lead accepted, from docs/architecture/user-model.md)

D1 to D6 are accepted as written in the M0 register: 16 KiB and 64 belief active-model caps, versioned byte-based whole-request counting with refusal of augmentation on routes without a verified budget, refinement budgets (128 episodes, 64 KiB excerpts, one in flight per scope), import formats (`.txt`, `.md`, versioned JSONL, 2 MiB per file, 10 MiB per batch, 1000 candidates), retention (active plus one previous revision, raw imports removed after adopt or cancel unless kept), and explicit source and route disclosure before any cloud use of imported text.

Source episode retention, set here because D5 left it open: keep at most 5000 episodes per scope and 180 days, oldest first, and forgetting a source removes its episodes at once.

D7 evaluation bar: the owner's own past decisions form the dataset, with a temporal split (earlier 70 percent for calibration, latest 30 percent as final holdout), and the no-model and simple-preference-list baselines are compared with identical context. Minimum 50 holdout items before any rate is claimed. core.qa owns the scoring rubric and writes it before M2.

For the M6b historical interaction dataset, the advisor-approved chronological lineage split supersedes the earlier 20 percent hash holdout: sort whole-session lineages by first decision timestamp, then reserve the latest of 50 lineages or 30 percent of available lineages, whichever is larger, capped at the available total. Train only on earlier lineages. This tests learning from the past to predict future decisions and prevents future-to-past leakage. If fewer than 50 lineages exist, place all available lineages in holdout and report `INSUFFICIENT_HOLDOUT` without lowering the 50-lineage bar. Exact-text duplicates across splits remain only in holdout. Plan item: 06-user-model/M6b.

D8 auto-answer: stays off by default. It can be enabled for one scope only if the holdout shows the model right on at least 95 percent of at-or-above-threshold items, the model beats both baselines, and the owner turns it on. Hard boundaries are never auto-answered. Manual suggestions say Unevaluated until then.

REVISIT: the 95 percent bar, the 50 item minimum and the episode caps once real data exists. Plan item: `06-user-model/M0`.

## 2026-10-22 Slice 03 judged ready, W1 of slices 05 to 08 opened (main.lead, advisor approved)

All three slice 03 items are accepted by the reviewer (receipts 00000002, 00000005, 00000006). Residue tracked, not blocking: Claude live generation, live fallback proof with a real second route, manual macOS sleep/wake, runtime-only footprint, other providers. Slices 05 to 08 W1 run in parallel with slice 04. Slice 04 screen captures and the designer grade stay first priority.

## 2026-10-22 Slice 05 W0 remaining gates (main.lead accepted proposals in PR 196)

1. Coalescing: at most one active occurrence per routine. After launch or resume, missed due occurrences collapse into one latest catch-up, with the skipped range and count recorded. No replay burst. A due occurrence during an active run is visibly held, not skipped. Catch-up window: 24 hours, older misses are recorded as skipped.
2. Paused interval: occurrences due while paused are recorded as skipped with the pause reason and never coalesced into catch-up. Resume affects future occurrences only. Run-now is the only way to run one, recorded as run-now.
3. Recurrence grammar: one-off instants and daily or weekly at a wall-clock time in a stored IANA zone, on the pinned Jiff, with no new parser crate. Anything else is a visible error. Revisit if the subset is too small.
4. Composer target: defaults to the project lead through an explicit seat picker. With no authorized lead it requires a target and says why. It never silently picks or creates a seat.

REVISIT: the 24 hour catch-up window and the no-parser-crate choice.

## 2026-10-22 Slice 05 W0 selects Jiff for named-zone resolution (architect, delegated by main.lead)

Select `jiff = "=0.2.38"` for the recurrence resolver, not tz-rs. Use `default-features = false` with `std` and `tzdb-bundle-always`, and an explicit `jiff::tz::TimeZoneDatabase::bundled()` handle. This is a dependency selection for W1 integration, not a Cargo manifest change or a delivered scheduler. main.lead delegated this obvious-default choice at 13:58 UTC. Plan item: `05-doing-the-work/W0`.

Reason: Jiff exposes `AmbiguousOffset::Unambiguous`, `Gap` and `Fold` directly. PR #177 at `9accd60e398f1b10f261d79357a6d815d073c919` observed both candidates on New York transitions, but tz-rs `unique() == None` alone mixes gap and fold and requires another offset classification step. Prefer the explicit enum over a second Hull inference rule. This is a narrow selection for timezone resolution, not selection of a recurrence grammar/parser or replacement of Hull's existing durable timestamp types.

Map the explicit gap to the accepted visible skipped-occurrence policy. For a fold, choose the earlier instant once. Do not use Jiff's default/compatible gap-shifting disambiguation. Invalid zone/civil input, unavailable data and timestamp conversion failure remain visible resolution errors, never UTC fallback or a skipped gap. Reject the `Etc/Unknown` sentinel as a routine's named zone even if the library can resolve it. Resolve preview and execution through the same adapter and database.

Use the bundled database explicitly for reproducible rule/data revisions rather than the global/system lookup or `TZDIR`. This intentionally trades bundled data size and reviewed updates for stable interpretation. Store the exact data revision and resolved occurrence instant with history; a reviewed data update affects future calculation only and does not rewrite past occurrences. W1 must carry the exact selected transitive database pin in Cargo.lock and retain license notices. No independent system timezone discovery is introduced.

Verified by design.researcher on Rust 1.88.0 under the shared Cargo mutex, using the exact features above: `jiff` 0.2.38, `jiff-core` 0.1.1, `jiff-tzdb` 0.1.9, and a scratch lock entry for `jiff-static` 0.2.38. The bundled data is IANA `2026e`; freeze `jiff-tzdb = "=0.1.9"` alongside the Jiff pin so the selected data revision is explicit. Jiff and jiff-tzdb declare Rust 1.70 and `Unlicense OR MIT`; the observed 1.88 run verifies this selected feature/dependency combination rather than inferring compatibility from a manifest alone.

The [unaltered researcher evidence](docs/research/w0-jiff-pin-evidence.md), SHA256 `200799bf0399dc786379f73eca0970a593f84b6eb354b16e4742329e6d5a224f`, records New York and Berlin one-hour gaps/folds, Lord Howe's half-hour gap/fold, ordinary/UTC mapping, invalid zone rejection, missing-database failure, and invalid civil input rejection. It also records that Jiff accepts `Etc/Unknown` as zero offset: rejecting that sentinel is Hull's adapter requirement, not a library capability demonstrated by the run. The check called the real selected library API in a scratch crate; it did not implement the Hull adapter, persist occurrence history or prove scheduler/restart behavior. No additional permanent test harness or CI check is introduced by this docs PR.

Primary sources checked 2026-10-22: [exact Jiff manifest](https://docs.rs/crate/jiff/0.2.38/source/Cargo.toml), [AmbiguousOffset API](https://docs.rs/jiff/0.2.38/jiff/tz/enum.AmbiguousOffset.html), and [explicit bundled database API](https://docs.rs/jiff/0.2.38/jiff/tz/struct.TimeZoneDatabase.html). The library documents system database preference for normal Unix use; Hull deliberately selects bundled-only lookup for this revision-pinned scheduler contract. Remaining W0 coalescing, missed/paused intervals, recurrence parser/grammar and workflow DTO gates remain open. REVISIT the selected pin/data revision through review when timezone rules or supported platforms change.


## 2026-10-22 Slice 05 W0 time, urgency and notification policies (main.lead accepted)

main.lead accepted these four policies at 13:31 UTC, delegating the gap/error split to design.architect. Plan item: `05-doing-the-work/W0`. Research input is PR #168 at `e1b84c2ca246026f3739938ab7d79d886708429d`; the policies below are accepted product choices, not claims that the research implements them or that W0 is complete.

### Recurring local time: earlier fold once, proven gap skipped

For a repeated local wall-clock time, choose the earlier UTC instant exactly once. Show the selected zone, offset and fold choice in the editor preview. Retain the scheduled local value, resolved instant and rule/zone-data revision in occurrence history so future timezone changes do not rewrite past occurrences. This earlier-fold choice agrees with [RFC 5545 section 3.3.5](https://www.rfc-editor.org/rfc/rfc5545#section-3.3.5). Hull's gap-skip policy is a separate product choice, not a claim to implement RFC 5545's missing-time interpretation.

The resolver boundary must distinguish `Resolved`, `SkippedGap` and `ResolutionError` outcomes (conceptual names, not frozen Rust symbols):

- Validate the local date/time and named zone first. A unique mapping resolves normally; a fold uses its earlier instant.
- Only a positively identified timezone transition gap becomes `SkippedGap`. Persist a visible skipped occurrence and reason before advancing the routine under its accepted recurrence policy. Never silently shift it to a different wall-clock time.
- An unclassified missing mapping, unavailable/corrupt zone data, invalid zone, range/overflow or platform failure is a visible `ResolutionError`, not a skipped occurrence. Do not dispatch or advance past it as though it succeeded. Keep the routine visibly blocked until repaired or explicitly changed, without a retry storm.
- Chrono's bare `LocalResult::None` does not prove a gap. The selected resolver adapter must supply transition evidence for the gap classification; without it, fail closed as `ResolutionError`. Preview and execution use the same rule. One-off work still requires an unambiguous validated instant before save, rather than silently dropping the request.

Primary API evidence checked 2026-10-22: [Chrono LocalResult](https://docs.rs/chrono/0.4.45/chrono/offset/enum.LocalResult.html) documents `Ambiguous` in earliest/latest order and `None` for both gaps and resolution failures. No concrete gap-detection API has been selected or established by PR #168; that remains an open W0 obligation, not an available capability. W0 must verify the selected adapter's concrete gap-detection API before freezing its dependency/version. Acceptance must cover a real named-zone fold and gap plus forced invalid-zone/resolution failure, with visible durable history/error distinctions. These are implementation requirements, not completed test evidence.

### Decision urgency and local notification policy

Urgency is requester-set `Normal` or `Urgent`, adjustable by the authorized lead. Sort urgency first, then oldest request within that urgency, with a stable identity tie-break. Blocked impact/count remains separate context, not an implicit urgency conversion. Do not infer urgency from model output or question text. These enum and privacy choices are lead-approved product policy, not conclusions attributed to external research.

Notify only for newly user-actionable decisions and delivery failures requiring user action. Routine success and every escalation hop do not generate banners. Consume the same durable notification event/decision IDs and revisions as the inbox, deduplicate event replays and suppress a foreground banner when that inbox already visibly presents the item. An edit alone is not a new actionable transition. Notification opening revalidates current scope, revision and authority before action. Permission denial must not break the durable inbox; the badge reflects Waiting on you.

Default previews are generic and reveal no question, project or asker, including on the lock screen. Richer previews require explicit opt-in. Notification content never includes credentials or tool arguments. This is optional local OS delivery while Hull is running under its existing lifecycle, not a remote transport, background helper or promise of delivery after Quit.

### Native macOS scheduling scope and remaining W0 gates

The execution target is native macOS. This is an accepted product scope statement, not a research finding. Wasm Local-time behavior is unsupported and cannot stand in for native DST acceptance. Recurrence resolves a stored named zone, not an implicit machine-local zone that changes an existing routine's meaning.

These decisions close only the four requested policy questions. Recurrence grammar/parser and exact timezone-data pin, coalescing/overlap, missed/paused interval handling, composer target and the owner-acknowledged workflow DTOs remain W0 obligations under the PLAN's W1 merge gate. No scheduler, notification delivery or acceptance pass is claimed by this documentation PR. REVISIT through a separate reviewed decision if a supported platform or any of these policies changes.

## 2026-10-22 Slice 03 item 1 is judged on OpenAI, Anthropic is out of item 1 (owner)
The live proof on Tayo's machine at 11:41Z passed on OpenAI (`provider=openai model=gpt-6.1-sol status=success stage=complete tool_result_ok=true`). Anthropic consent and token exchange worked but generation returned `status=failed stage=generate reason=other`; the old output did not include enough detail to establish the cause. Owner direction: one working provider is enough, so Anthropic diagnostics are a side track for one seat and do not block item 1 or any other slice. The reviewer accepts item 1 on OpenAI alone if: cost is recorded non-None (add `gpt-6.1-sol` rates from a primary source, or use `gpt-6-astra`), a first-route failure shows real second-route completion with two persisted attempts and usage rows, and a persisted tool-call row exists. Evidence goes in `docs/reports/slice-03-item1-evidence.md`, which supersedes `live-proof-retraction.md`. Item 3 stays withheld until the evidence lands. REVISIT when the redacted Console HTTP status and Anthropic `error.type` are available.

## 2026-10-22 Provider auth (final, owner)
Both providers use OAuth sign-in written in Hull's own code, with tokens in Hull's own Keychain entry, refreshed by Hull. **OpenAI:** official Sign in with ChatGPT plan usage: `client_id=dynamic_agent_client` on first sign-in, store the issued `oaiapp_` client id, stable per-machine `ext_agent_host_id`, `127.0.0.1` loopback, PKCE S256, scopes `openid profile email offline_access resource.invoke chatgpt.tokens.use.direct`, `resource=https://api.openai.com/v1`, Responses API. Source: developers.openai.com/siwc/token-sharing-open-source and `/sign-in` (read 2026-10-22). Just try the registration. If it fails, the OpenAI API key is the fallback and the advisor is told. **Anthropic:** the standard Claude subscription OAuth flow with its public client id and endpoints, PKCE. The owner decided subscription use through third-party harnesses is fine and the risk is not raised again. Record the endpoints, client id and a primary source in PROVENANCE. **Optional small fallbacks:** the user's own `claude` CLI run headless, and Keychain API keys. Never use the Codex client or another tool's identity, never read another tool's token files or env, no jcode code (study-only rule). Order: PR2 Keychain store plus API-key entry, PR3 OpenAI sign-in, PR4 Claude sign-in, then fallback/cost, then the live proof on both sign-ins. Tayo's one-time browser consent is a single ask, not a blocker.

**2026-10-22 follow-up:** Keep Anthropic's official Console OAuth (`platform.claude.com`) rather than switching to an unverified `claude.ai` authorization surface. The official subscriber API-credit guidance says eligible Max/Team subscribers can link one Claude Console organization and receive monthly credits for Claude API and their own apps/agents; when that Console organization has no credits, API requests stop. This is the supported way for Hull's Anthropic API calls to use linked plan credits. The earlier live generation failure is not yet confirmed as a balance issue; report only redacted HTTP status and Anthropic `error.type`, never the response body. Source checked 2026-10-22: https://platform.claude.com/docs/en/about-claude/api-credits-for-subscribers.

**2026-10-22 13:47Z, owner via advisor, GO (supersedes the follow-up above and a short 13:46Z hold):** Anthropic moves to the Claude subscription OAuth flow, written in Hull's own code. Use Anthropic's public Claude subscription OAuth client id, the `claude.com/cai/oauth/authorize` URL, and the token URL, redirect, scopes and `anthropic-beta` headers or request shape that subscription tokens need, as learned from open-source implementations. Console tokens refresh but are not accepted by `/v1/messages`, which was the live failure. Hull keeps its own user agent and never sends any other tool's name. `live_proof` must map every `ProviderError` variant to its own reason, not `other`. Sources go in `docs/PROVENANCE.md`. REVISIT only if the owner says otherwise.

**2026-10-22 request-shape probe:** The first Hull-owned Claude subscription request reached `/v1/messages` but returned HTTP 429 `rate_limit_error`. Try the minimal protocol markers identified in the pinned source: the Agent SDK identity as the first OAuth system block plus `claude-code-20250219` alongside the existing `oauth-2025-04-20` beta. Keep Hull's user agent, omit billing markers, and verify with the existing live proof before claiming these markers are sufficient. See `docs/PROVENANCE.md` for source attribution and the dated outcome update.

## 2026-10-22 PR2 provider API keys use Hull's Keychain namespace
Use `keyring-core` 1.0.1 with `apple-native-keyring-store` 1.0.2 for the Hull-owned provider API-key store. `keyring-core` exposes the Entry/store API and platform-independent mock store; the Apple backend's `keychain` feature uses the macOS login Keychain. Keep the Apple dependency target-specific, disable default features, and use only the `keychain` feature. Both crates declare MIT OR Apache-2.0 and Rust 1.85 minimum. That package metadata was compatible with the then-current Rust 1.88 policy; Hull's current declared minimum is Rust 1.99. Checked the latest crates.io releases and metadata on 2026-10-22: keyring-core 1.0.1 published 2026-10-13; apple-native-keyring-store 1.0.2 published 2026-08-06. The API-key store is an adapter-injected `CredentialSource`, keyed by Hull `CredentialRef`, and maps backend failures to redacted Hull errors. This PR is the API-key fallback surface only; future sign-in flows remain separate work. Sources: [keyring-core crate](https://crates.io/crates/keyring-core), [keyring-core API](https://docs.rs/keyring-core/1.0.1/keyring_core/), [keyring-core mock store](https://docs.rs/keyring-core/1.0.1/keyring_core/mock/), [Apple-native store crate](https://crates.io/crates/apple-native-keyring-store), [Apple keychain store API](https://docs.rs/apple-native-keyring-store/1.0.2/apple_native_keyring_store/keychain/), [Apple Cargo manifest](https://github.com/open-source-cooperative/apple-native-keyring-store/blob/main/Cargo.toml). REVISIT if Hull adopts a different platform credential backend or deployment target.

## 2026-10-22 No one-off CI checks or tests (owner standing rule)
Tayo, verbatim: "i don't want all these unnecessary CI checks that we've added for 1 off reasons, same with tests, and that's a standing rule ygm. it ads bloat and mess". CI is fmt, clippy, test and doctest only. Keep tests that cover real product behaviour. Do not add checks or tests that exist only to pin a one-off incident or a process rule. mission-status stays a plain script the merger runs to keep docs in sync, not a CI gate. The planned reference-dependency CI guard is cancelled, the study-only rule below is enforced by review. Cleanup of the existing mission-status CI step, its hardening and one-off tests is a separate PR. REVISIT only if the owner says otherwise.

## 2026-10-22 Reference repos are study-only (owner correction)
Owner rule, final (13:45Z, supersedes the earlier wording): there is no research limitation. Read jcode, OpenRig, Zed and any open-source repo with working OAuth (opencode, pi and others) freely to learn how they do it, and implement the same protocol in Hull's own code. Primary vendor docs are not required. The one remaining rule is no runtime dependency: Hull code never reads their files or environment (`~/.jcode`, `JCODE_HOME`, `~/.openrig`) and never calls their binaries. Hull owns its own auth, credentials (macOS Keychain under Hull's own name, plus API-key entry) and sign-in. Licences still apply: copy the protocol, not the files, and record sources in `docs/PROVENANCE.md`. This reverses what #117 and #128 did, which read the Jcode credential source at runtime. Removal and Hull's own auth are tracked as slice 03 F3c. REVISIT only if the owner says otherwise.

## 2026-10-22 Obvious defaults, do not wait for the owner
Owner rule (icons sat undecided until he asked). When a choice has a clear modern open-source default (icons, fonts, small crates, formats), the seat picks the current maintained option, checks the licence and latest release, records it in `DECISIONS.md` and `docs/PROVENANCE.md`, and proceeds. Escalate only for paid or irreversible choices, or ones that change product direction. The icon pick, Lucide 1.61.0 (ISC), is recorded in the UI brief PR #132. REVISIT only if a seat picks something the owner later rejects.

## 2026-10-22 Wide Toggle sidebar hides the sidebar (design.designer)
The brief only defined Cmd-\ below 960 px (overlay over the rail). The PR #130 grade found that at 1280 x 800 the toggle switches the sidebar to overlay mode, which changes almost nothing on screen while the palette says "Show or hide the seat sidebar". Decision: at 960 px and wider, Toggle sidebar hides the sidebar and the main region takes the full width, the same as Zed's `workspace::ToggleLeftDock`. Workbench section 2 and C6 are updated. Not a REVISIT.

## 2026-10-22 Slice 04 brief: attention-only status labels, Lucide icons, realistic fixture, stricter UI gate (design.designer, owner-accepted audit items)
The owner, via advisor-lead and main.lead, accepted audit items G4, G3 and the realistic default fixture. Workbench brief changes: roster rows show the status word only for Waiting, Failed, Stale and You. Running and Idle show the glyph alone, with the word kept in tooltip and accessibility label. Proven by a before/after mock from the native capture next to Zeron. Icons are Lucide 1.61.0 (ISC) at stroke 1.5, 16 px, vendored per file. Status glyphs are Hull-drawn SVGs. Lucide was picked over copying Zeron's Solar-style icons because Zeron records no license for them and Solar is CC BY 4.0. The default fixture is a 12-seat realistic team; stress rosters use explicit `--capture-fixture populated --seat-count N --data-dir <scratch-dir>` flags. UI merge gate: before and after captures inline in every UI PR, designer native grade of the built head, rows Pass, Fail or Not graded, no Partial. REVISIT: the owner may prefer Zeron-exact icons with CC BY attribution.

## 2026-10-22 UI audit decisions (owner, via advisor)
Accepted from `docs/reports/ui-quality-audit.md`. R10: the next UI PR after #130 builds a static seat header, tab strip and control bar on the fixture before other polish, and removes the "coming in the next UI increment" copy. G4: show the status label only for Waiting, Failed, Stale and You, brief changed first, then built. G3: one SVG line-icon set, in the same push. The default fixture becomes a realistic roster (mostly Idle and Running, real-looking names), with the 100-seat stress fixture kept as a non-default state. Merge gate from now on: no UI merge without an inline before/after capture and the designer's native grade in the PR, and no Partial rows. REVISIT after the next UI PR is graded.

## 2026-10-22 Read the reference source before probing integration bugs
Owner rule: on an integration bug a seat reads jcode or OpenRig's working code first and mirrors it, instead of guessing or retrying. Recorded in `docs/qa/test-plan.md` because AGENTS.md is generated and gitignored. Also opened a UI quality audit (`docs/reports/ui-quality-audit.md`, designer) after the owner judged the built UI poor, to separate process causes from unbuilt work. REVISIT after the audit lands.

## 2026-10-21 F2b staged-write conflict recovery
For project-file writes, persist the intent before touching the target, stage and verify the new bytes, compare the target against the expected missing/hash state, preserve the original before replacement, rename, and hash the installed bytes again. Any observed mismatch settles as a conflict and never claims success. The filesystem does not provide a portable compare-and-swap across the check-to-rename interval, so a concurrent human edit in that residual window cannot be prevented with this API; the post-install hash detects and reports the changed result. A real-filesystem acceptance test covers a changed target conflict without overwriting the human edit. REVISIT if a required platform provides a portable atomic conditional-replace primitive or evidence demonstrates this boundary is insufficient.

## 2026-10-21 F2b file-write settlement event
Add `FileWriteSettled` as a distinct additive event in F2b, carrying the write command, project, run, path, terminal status, expected `new_hash`, and observed hash or conflict reason. Keep the expected and observed versions separate so recovery and audit can identify which requested content was installed or conflicted without storing file contents in events. REVISIT if a future event schema needs a separately versioned outcome payload.

## 2026-10-21 Keep F2b as one Store PR
Keep run/attempt/effect recovery, staged writes, per-attempt usage, transcript commits, and their acceptance tests in one F2b Store PR. They share the same durable schema and Store transaction boundary, and the independent black-box suite validates their interactions against one public facade. The PR remains additive to merged F1/F2a names. REVISIT if a later migration or review boundary requires a separate independently shippable store change.

## 2026-10-21 Transcript commit belongs in F2b Store
Add `Store::commit_transcript` in F2b to atomically persist the artifact reference, `TranscriptCommitted` event, and command receipt after the caller has written and verified the artifact. Exact command replay returns its original receipt before fence checks; new commits use the immutable `RunContext.owner` fence, including after lease release or queue handoff. Runtime owns artifact writing and the async boundary. REVISIT if later artifact durability evidence requires Store itself to own filesystem installation.

## 2026-10-21 Update open PRs by merging main
When `origin/main` advances during an open PR, merge `origin/main` into the feature branch, then push a normal fast-forward update. Do not rebase, force-push, or replace the PR. The second lockfile-changing PR to merge regenerates its additive lock delta from the updated main, as recorded in the lockfile policy. REVISIT only if repository branch policy changes.

## 2026-10-21 Synchronous SQLite store, asynchronous Runtime
Lead approved core.impl's synchronous F2a Store facade. Runtime owns the bounded async-to-blocking execution boundary, not the app or a second store process. Reason: SQLite operations and its connection mutex are blocking; an async signature alone does not make them nonblocking. Canonical command payload hashing stays inside Store. The initial concrete methods replace the proposed generic async apply/renew surface in the [foundation contract](docs/architecture/foundation-interfaces.md#2-hull-store-durable-commands-fencing-and-replay). No SQLite waits on Tokio worker/GPUI UI threads, transactions across network awaits or unbounded blocking-task fanout. Once a command is admitted, dropping its awaiting future is not rollback: recover its committed receipt by CommandId before retry. core.impl-2 owns wrapper backpressure/shutdown tests and consumer acknowledgement before runtime integration. REVISIT: if measured contention or cancellation/shutdown evidence requires a different bounded in-process writer mechanism. No dependency or extra process is selected by this decision.

## 2026-10-21 Provisional UI performance targets before U0
Propose [ADR 0007](docs/adr/0007-ui-performance-budgets.md) for lead/QA acceptance: process-cold usable-shell startup median <=500 ms and rough empirical p95 <=1,000 ms; UI-thread work p95 <=5 ms/p99 <=8.3 ms; scroll input-to-visible p95 <=50 ms/p99 <=100 ms; 60 Hz required-frame misses <=1% and no >100 ms interaction stall. UI-only incremental RSS investigation budgets are 64 MiB at one idle seat, 128 MiB at 20 active seats and 256 MiB observed peak at 100-seat render stress. None has been measured or imposed by the owner. Reason: convert GOAL's fast/light requirement into a testable pre-measurement decision without confusing the spike's 92 ms first-Render proxy or 5,692,672-byte executable with startup/RSS. Apple primary responsiveness guidance supports reserving UI-thread time, not Hull's launch or memory numbers. QA confirmed UI attribution/stress must stay separate from the real Runtime GOAL 13 total/amortized 1/5/20 cells and requested explicit tail sample counts/correlation disclosure. U0 reruns the bounded spike on pinned Rust 1.99.1 and establishes native measurement signals; U7 must still exercise the integrated app. REVISIT: lead/QA may revise provisional budgets with preserved evidence and independent review before a subsequent acceptance run, never erase an observed miss by loosening the same report's threshold. No owner re-approval, new paid service or benchmark process is introduced.

## 2026-10-21 Keep provider call references separate from Hull identity
Keep UUID `ToolCallId` as Hull's internal key and add a validated opaque serializable `ProviderCallId` on the normalized `ToolCall`. It is optional for local proposals, required for provider calls whose protocol needs it, and persisted in committed assistant messages before dispatch. `ToolResult` references only the internal key and adapters join the persisted originating call, scoped by attempt/route, rather than using a volatile cache. Reason: OpenAI `call_id` and Anthropic `tool_use.id` are external strings, not Hull UUIDs. Their exact references must survive restart, parallel completions and repeated external IDs across attempts. Both core.impl and core.impl-2 acknowledged this shape on 2026-10-21. core.impl owns its implementation and serialization regression in F1 PR #21, provider/runtime owner owns wire encoding and reopened-store integration. See [foundation contract](docs/architecture/foundation-interfaces.md#internal-identity-and-provider-correlation) for checked primary sources and failure cases. Required response continuation handles or opaque signed/encrypted state remain an API-specific capability, not a generic core wire struct or permission to persist plaintext hidden reasoning. REVISIT: only when an adapter's selected API/model requires that separate durable continuation path.

## 2026-10-21 One Tokio runtime and shared cancellation token
Use Tokio for the single in-process async coordinator and `tokio_util::sync::CancellationToken` for provider/MCP/runtime cancellation. Reason: the [pinned jcode harness](https://github.com/tayoonabule/jcode/blob/9aad73a2ce973c0c9e3be575b6e77cad317b5055/crates/jcode-agent-runtime/src/lib.rs) already uses Tokio and its Notify cancellation edge cases, and the foundation MCP/provider boundaries need the same runtime-compatible primitive rather than separate custom cancellation flags. Runtime owns a fresh parent token per run and child tokens per attempt/effect. Core retains plain values and no Tokio dependency. The token is an interruption signal, not durable authority: the committed cancellation state and owner fence remain checked atomically at dispatch. [Official token documentation](https://docs.rs/tokio-util/latest/tokio_util/sync/struct.CancellationToken.html), checked 2026-10-21, documents child isolation and non-atomic propagation across children. core.impl owns shared dependency/lock edits after consumers confirm exact stable versions, features and workspace MSRV compatibility. This decision selects libraries, not an unverified version or a claim of compiled integration. REVISIT: only if the actual RMCP/provider build exposes an incompatible runtime/MSRV requirement. No second runtime or async framework is added.

## 2026-10-21 Away presence and authority are separate
Architecture proposes one app-wide away switch while authority stays versioned and scoped per project, seat, tool and destination. GOAL specifies a switch, not a mandatory timeout. Research's timed-expiry suggestion remains an optional user-selected feature, not an invented default cap. Hard limits never relax through presence or inferred confidence. Reason: preserve simple owner control without global permission expansion. REVISIT: evaluate optional expiry in slice 07 UX and test prior-policy restoration across sleep/restart if selected. No autonomy subsystem is scaffolded now.

## 2026-10-21 V1 scheduling requires a running, awake app
Lead approved a resident coordinator while windows are closed, independent dormant-seat shutdown, and no helper or LaunchAgent in v1. Full Quit stops scheduling. Launch/resume reconciles due occurrences under explicit catch-up policy, running eligible routines or surfacing them in the return briefing. Reason: deliver the simplest native lifecycle without pretending in-process scheduling can wake a quit app or sleeping machine. ADR 0002 records the boundary and real lifecycle checks still required. REVISIT: GOAL requirement 7 and away mode imply unattended wake, so assess native wake/background support if this awake-only limitation is insufficient. This is an approved known gap, not fulfillment of that broader requirement.

## 2026-10-21. Repo and team setup (advisor-lead)
- Repo is private `tayoonabule/hull`, default branch `main`. All changes land through PRs to main. The Hull lead and advisor-lead may merge after checks pass and an independent review approves. Never force-push.
- Licence: none chosen yet, repo stays private. Sources are MIT (jcode) and Apache-2.0 (OpenRig); Zed is GPL/AGPL for the app and Apache for GPUI, so do not copy Zed app code, study it and use GPUI under Apache only. `REVISIT`: pick a licence before any public release.
- Mission and slices follow GOAL.md build order: research and spec, architecture, then phases 1 to 6. Each phase must work end to end before the next starts.

## 2026-10-21 Startup files and slice 01 split
Commit AGENTS.md, .agents/ and .rig-handoffs/ ? No: ignore all three (seat startup/handoff scratch, machine-specific). Slice 01 research split across 5 seats per advisor brief. REVISIT: none.

## 2026-10-21 Mobbin unavailable
Mobbin MCP not authenticated (interactive login needed). Slice 01 docs mark Mobbin patterns UNVERIFIED and cite OSS/local evidence. REVISIT: rerun Mobbin pass for UI docs once logged in.

## 2026-10-21 Omnigel is concept-only
Omnigel bundle (incl. Crews, Instant-SME) has no licence. Study ideas only, port no code. Reimplement from GOAL.md concepts. jcode ports pin a committed SHA, not the dirty tree. REVISIT: if Tayo confirms he owns rights, ports become allowed.

## 2026-10-21 "Fully Rust" and native deps
Interpretation: Hull's own code is Rust. Thin FFI to native engines (whisper.cpp, sherpa-onnx) is allowed for voice behind a trait, with a pure-Rust or cloud fallback path. Slice 02 ADR must confirm. REVISIT: if Tayo wants zero C/C++ in the build.

## 2026-10-21 Review gate with one GitHub account
All seats share the tayoonabule account, so GitHub cannot record a non-author approval. The reviewer's written verdict on the PR (no blocking findings) is the approval of record. Lead merges after that plus green CI once CI exists. REVISIT: add a bot or second account for formal approvals.

## 2026-10-21 One pin baseline for jcode and OpenRig
Research docs mixed local-only SHAs (jcode bbdca49, openrig 3ac2864) and remote fork heads (jcode 9aad73a, openrig e69be7b). Baseline is the remote fork heads, because they are reachable and citable. Local-only refs are replaced in one pass. Ports must still cite a pushed SHA.

## 2026-10-21 CI is advisory
Branch protection returns 403 on this private plan, so green CI and reviewer verdict are enforced by process, not GitHub. Lead merges only with both. REVISIT: enable protection if the plan changes.

## 2026-10-21 Start core/store before PLAN.md
Advisor directive: no idle seats. core.impl starts hull-core and hull-store from the merged architecture docs while the architect finishes foundation-interfaces.md. Interface drift is reconciled early, not after. REVISIT: none.

## 2026-10-21 Merge rule (advisor, owner not paying for protection)
Branch protection is unavailable on a private free-plan repo. Rule: merge only when `gh pr checks` is green AND the reviewer's written verdict says Merge OK. Never merge on red or missing CI. Docs-only PRs before CI existed were merged on reviewer verdict alone. Proof evidence stays in slice PROGRESS and docs/reports until the rig proof workspace bug is fixed, then it is judged with rig proof.

## 2026-10-21 Previous workspace minimum (superseded 2026-10-23)
RMCP 3.6.0 (required by ADR 0005) declared rust-version 1.88, so the scaffold minimum was raised from 1.85 to 1.88 at that time. This historical decision is superseded by the single-toolchain policy below. Keep the record as history, not as a current support or validation requirement.

## 2026-10-23 Single supported Rust toolchain and Cargo serialization (main-lead)
The workspace declares Rust 1.99 and pins Rust 1.99.1 in `rust-toolchain.toml`. CI and local project gates use that toolchain only. Do not maintain a separate 1.88 MSRV or run `+1.88` compatibility gates. Local Cargo commands are serialized by `docs/scripts/cargo-gate`, which holds a kernel advisory lock on the persistent `/tmp/hull-cargo.lock` file for the full child-command lifetime. Never unlink that file while processes may be waiting on it, since doing so could split waiters across lock inodes. REVISIT: if the project explicitly changes its supported Rust policy.

## 2026-10-21 ADR 0007 accepted as provisional
Lead accepts ADR 0007 (U0 numeric performance targets) as merged in PR #26. All budgets are Hull choices, provisional and unmeasured. They become binding only after U0 timings on the 1.99.1 pin, and any change after that needs an ADR update. REVISIT: after U0 measurement.

## 2026-10-21 Lockfile policy
Each PR carries its own Cargo.lock delta because CI runs --locked. On a lock conflict the second PR to merge regenerates from origin/main.

## 2026-10-21 F2a queue events and PR-update policy
Additive QueueItemCreated, QueueItemClosed, QueueItemHandedOff and QueueItemCloseReason go in the F2a PR as a separate first commit (documented in PR #25). To update an open PR after main moves, merge origin/main into the branch. No rebase, no force-push, no replacement PRs.

## 2026-10-21 SQLite store uses bundled rusqlite and fs4 lock
Choose rusqlite 0.40.2 with its bundled SQLite feature for the single local transactional store, and fs4 1.1.0 for an OS-level exclusive coordinator lock held for the Store lifetime. Use tempfile 3.27.0 only for acceptance tests. Reason: rusqlite provides direct synchronous SQLite transactions and bundled libsqlite3-sys fixes the linked engine version instead of depending on an arbitrary host SQLite; the bundled header at libsqlite3-sys 0.38.2 identifies SQLite 3.53.2 (3053002), above the required 3.51.3 floor. fs4 provides a small cross-platform file lock without introducing another coordinator service. Cargo metadata and the bundled header were checked 2026-10-21. The store verifies the actual runtime SQLite version and foreign_keys, WAL, and synchronous=FULL pragmas on its live connection, and acceptance tests exercise the lock and rollback with real temporary SQLite files. Store remains synchronous because SQLite work blocks; Runtime owns the async boundary and must offload it to a blocking worker. REVISIT: if supported target packaging cannot build bundled SQLite or file locking does not hold on a required filesystem.

## 2026-10-21 MCP HTTP transport dependency stack
F4 uses RMCP 3.6.0 with its reqwest Streamable HTTP client feature and direct reqwest 0.13.5, pinned in the workspace and lockfile. The selected reqwest features are `http2`, `json`, `rustls`, `stream`, and `system-proxy`; the locked TLS path includes rustls 0.23.46, rustls-platform-verifier 0.7.1, and AWS-LC 1.18.2/0.46.0. See ADR 0006 for the complete resolved stack. This records the native build dependency as part of the accepted Rust-owned architecture, not as a zero-native-dependency claim. REVISIT: when transport features or the lockfile change.

## 2026-10-21 PR #30 merged before reviewer supersede
Lead merged PR #30 at 06:31Z on Merge OK plus green CI. The reviewer superseded it to Do not merge at 06:32Z after the architect's approved-route edge repro (decide() returned RetryAt for an unapproved route) and the Retry-After shortening P2. Nothing consumes decide() yet, so no behaviour shipped. Both P2s are the first item of the next providers PR, and no adapter may use decide() until they are fixed and reviewed. Process change: for code PRs, wait for the architect's interface-watch result when one is running before merging.

## 2026-10-21 Parallelise behind the F5 critical path (advisor, Tayo away)
The foundation gate applies to merging UI integration with the real runtime, not to building UI. Changes:
1. ui.impl and design.designer start slice 04 shell, palette and seat view on fixture data behind a fake runtime trait now. The trait lives in the UI crate, mirrors the F5a1 facade signatures from foundation-interfaces.md, and is swapped for the real facade only after the foundation gate. Performance numbers (U0, ADR 0007) are still measured only on the 1.99.1 pin and still not committed until the gate. REVISIT: if the fake trait drifts from the real facade, the architect flags it.
2. F3b real vendor adapters (Anthropic and OpenAI first) run in parallel on a free seat. They need only the provider trait from #42 and touch only crates/providers/src/adapters/**, disjoint from runtime. No paid calls, no keys in repo, wire tests against local fixtures.
3. design.architect drafts the slice 06 plan, then reviews F2b for interface drift.

## 2026-10-21 F3b credential and wiring seam
Adapters resolve credentials through a small CredentialSource trait injected per adapter. An env-var source (ANTHROPIC_API_KEY, OPENAI_API_KEY) is the dev and test default only. Secrets have no Debug or Display and are redacted as key_REDACTED. The keychain-backed source belongs to slice 06 (user model). F3b adds only the reqwest dep and a `pub mod adapters;` line outside crates/providers/src/adapters/**, because core.impl-2 has uncommitted edits to provider.rs and lib.rs in the F5a1 worktree. Second PR to merge resolves conflicts by merging origin/main. REVISIT: slice 06.

## 2026-10-21 GPUI 0.2.2 future-incompat warnings accepted for now
On the 1.99.1 pin the locked GPUI 0.2.2 build exits 0 with future-incompat warnings from block 0.1.6 and proc-macro-error2 2.0.1. As of 2026-10-21 each is the newest published release, so no update clears them. Accepted because the toolchain is pinned in rust-toolchain.toml, so a future Rust release cannot break the build until we choose to bump. Rule: any toolchain bump must first run cargo report future-incompatibilities and re-check these two crates. REVISIT: at each toolchain bump, and if upstream GPUI ships a fix. Note source: ui.impl scratch U0-future-incompat-note.md, to be attached to the U0 PR.

## 2026-10-21 Slice 04 visual brief accepted (U2a)
Lead merged PR #48 at 07:39Z on the reviewer's Merge OK and green CI. `docs/design/slice-04-workbench.md` is now the visual authority for slice 04: ui.impl encodes its tokens in `Theme`, and U7b grades screenshots against its checklist C1-C14. A value changes in the brief first, then in code. Follow-up PR: `border_strong` changed to `#76767f` dark and `#7a7a83` light, so it is at least 3:1 on every fill including hover and selected (reviewer P3). C4 gained the rail-mode keyboard path. The Mobbin board now names the query that returned each screen. Plain and Emergent were dropped because their IDs did not come back for their original queries (Plain appeared for a different query, without its original provenance). Hull uses the system fonts (SF Pro, SF Mono), not Zeron's Geist, to keep startup and bundle size down. REVISIT: if a brand typeface is decided, and when U7b measures contrast on rendered pixels rather than token values.

## 2026-10-21 F5a1 scope: no seat creation in the Runtime facade (main.lead)

The Store has no create_seat API, and F5a1 does not add one. Runtime::submit takes an existing SeatId as owner, and tests use SeatId::new() as the Store acceptance tests already do. Seat registry and creation belong to the slice 04 and 05 seat work. The initial snapshot is the provider-only run and task projection plus the Store cursor, not the slice 04 SeatViewSnapshot. commit_inbox_answer stays a slice 06 design item, outside F5a1. Proposed facade names, pending the F5a1 owner's confirmation in its PR: Runtime::submit(RuntimeCommand) -> CommandReceipt, snapshot(ProjectId) -> SnapshotWithCursor, events_after(ProjectId, EventCursor) -> EventPage, shutdown(ShutdownMode) -> ShutdownReport.

## 2026-10-21 Slice 04 U2b: seat-name accessibility label blocked by GPUI 0.2.2 (main.lead)

GPUI 0.2.2 has no accessibility tree or AccessKit API, so a real VoiceOver label for truncated seat names cannot be exposed. U2b ships middle-ellipsis truncation, a tooltip and a tested accessibility-label helper, and records brief item C5 AX as BLOCKED. No fake label. This is a known v1 limitation until a framework or native NSAccessibility bridge exists. REVISIT: at the next GPUI bump, and before any accessibility claim for the app.

## 2026-10-21 F5a1 replay design: Store admit_generate (main.lead, architect ruling)

PR #66 merged as squash cde21af (PR head 78f48d7). Generate admission is durable in the Store: admit_generate reconciles CommandId, operation and a versioned full-payload hash in one immediate transaction, then acquires the owner generation and persists the run and one immutable admission receipt. Store::replay_generate is a read-only fast path that runs before current route validation, so a replay after restart returns the original receipt even if the route is gone. Changed payload returns CommandPayloadConflict. Only a newly admitted command may start an attempt or dispatch to a provider. No complete_generate and no terminal-receipt rewrite. Reported usage is kept on Incomplete. Open reviewer P3s moved into F5a2: start_attempt failure after admission leaving the run Running with the lease held, and replay of a failed run returning an OK receipt that hides the failure. REVISIT: if F5a2 shows the single admission receipt is not enough for clients.

## 2026-10-21 Slice 04 U2c: roster name truncation at 18 characters, glyph size means ink (design.designer)

At the default 248 px sidebar, a 24-character name plus the status label and the 28 px age column does not fit. In native capture of PR #80, the long-name row lost its age. The brief now truncates at 18 characters, so the label and age never clip. "Status glyphs 8 px" now explicitly means 8 px of visible ink, plus or minus 1, with per-glyph font sizes measured from a native capture. Evidence: `missions/hull-v1/slices/04-ui-and-seat-view/proof/visual-review.md`, PR #80 section. REVISIT: allow more characters when the sidebar is resized wider than 248 px.

## 2026-10-21 CI runs on a self-hosted Mac runner (advisor-lead, owner away)

At 12:24Z GitHub-hosted Actions stopped starting jobs on this private repo ("recent account payments have failed or your spending limit needs to be increased"). Billing is the owner's call, and he is away. GitHub's docs say self-hosted runner usage is free, so CI now runs on a runner registered to this repo on the owner's Mac (`hull-mac-local`, labels `self-hosted, macOS, ARM64, hull-local`). It runs at low priority, one job at a time, from a fresh checkout. The checks are the same (fmt, clippy -D warnings, tests, doctests), so the merge rule is unchanged: green CI plus reviewer approval. REVISIT: switch back to `macos-latest` if the owner restores Actions billing, or keep self-hosted if it proves reliable.

## 2026-10-21 Slice 04 U3: command palette brief (design.designer)

The U3 palette spec is `docs/design/slice-04-palette.md`, checklist rows C15 to C30. Choices that change or add to workbench section 7: the selected row carries a 2 px `accent` bar, because the `selected` fill alone is 1.19:1 (dark) and 1.29:1 (light) against `raised`, below the 3:1 non-text rule. The open field shows an `esc` keycap instead of `⌘K`. Unavailable actions are listed only when a query is typed, stay selectable, and show their reason. Ranking is plain word tiers with recent use as a tie-break only, and no subsequence fuzzy match. Seat results are capped at 50 with a "more seats" line, so no virtualization is needed. No scrim. C24 and the terminal-focused half of C23 are deferred to U6a, because `main` has no terminal before it (reviewer P2 on PR #91). REVISIT: fuzzy matching once real usage shows misses, and the ⌘⇧T, ⌘O and ⌘\ bindings once Runtime actions arrive.

## 2026-10-21 Slice 03 scope: live-provider proof and F3b (main.lead, advisor decision)

- **Live provider proof is in the gate.** One short tool-call run each against Anthropic and OpenAI, using the existing local auth. Record the cost. No new keys, and nothing printed or committed.
- **F3b broader provider matrix is deferred out of slice 03.** The foundation gate is Anthropic and OpenAI plus fallback. The remaining jcode baseline providers are picked up by a later slice that needs them. REVISIT then.
- **Build load cap.** See docs/qa/test-plan.md, "Build load rules for seats".
- **Slice work is tracked as tagged qitems** (`--mission hull-v1 --slice <id>`) in progress with the owning seat, and `slice.yaml` carries planned owners under `sdlc.components`.

## 2026-10-21 Merge gate: local checks, CI is the backstop (advisor decision, Tayo's direction)

CI was the bottleneck: one runner queue, every worktree compiling from scratch. Changes:
- sccache and `jobs = 4` are on machine-wide in `~/.cargo/config.toml`. Do not delete the shared cache.
- **The local gate is the merge gate.** The author runs `cargo fmt --check`, `clippy -D warnings` (both toolchains for code) and `cargo test` on the touched crates and posts the result. The reviewer approves on that evidence plus the diff. main.lead merges on that approval without waiting for CI.
- CI on main after merge is the backstop. If main goes red the author fixes it before anything else.
- Draft and WIP pushes do not need CI (`[skip ci]` is fine).
- One PR per F-item. No stacks of 4 to 6 small PRs per feature.
- Merge still uses `--match-head-commit`, and a moved head voids earlier approvals.

## 2026-10-22 U0 budget and GPUI pin freeze (main.lead direction)

Freeze ADR0007's existing numeric targets before new U0/product measurements, without changing any table value, workload, sampling rule or the distinction between presented output and first-Render proxies. This supersedes the 2026-10-21 deferral of binding thresholds until calibration. Thresholds are accepted engineering choices, not measured achievements. Missing native measurement signals remain unavailable/open, never inferred passes. Any later threshold revision is a separate reviewed ADR retaining original misses.

ADR0004 selects the existing exact `gpui = "=0.2.2"` family on Rust 1.99.1 with the committed lockfile. This does not upgrade dependencies or establish newest-release status, native accessibility, variable-height performance or license acceptance. A required capability gap needs a reviewed exact-family exception before adoption. ADR0001-0006 decision headings now reflect their existing accepted dispositions; no old implementation acceptance is manufactured. U0 native rebuild/instrumentation and U7 integrated acceptance remain separate deliveries.

## 2026-10-23 W3a implementation gate narrowed (main.lead)

Slice 05 PLAN line 32 blocked all implementation until slices 03 and 04 were accepted. W1 and W2a already merged under planned contracts, and the architect confirms native 04 acceptance is not a technical dependency for the isolated Runtime facade. The gate for W3a coding is now: merged W2a plus the stable F5 and control API. Real F5 and guard behaviour acceptance stays mandatory before W3a merges. Native 04 acceptance stays a dependency for integrated slice 05 acceptance. REVISIT if the F5 or control API changes shape.

## 2026-10-23 W3a acceptance form (main.lead)

PLAN W3a asks for a public facade example. The public Runtime plus real SQLite integration test `crates/runtime/tests/work_routing.rs` exercises the same path with the real store and the normal Generate and tool broker (project.write_file), including replay, fencing, evidence and User-only acceptance, and it is run by QA and independently by the architect. It is accepted as the W3a facade acceptance, so no `crates/runtime/examples` file is required. The guard behaviour named in the W3a gate belongs to the W3b delivery surface and is checked there, W3a adds no guard path. REVISIT if the reviewer or Tayo wants a runnable example for documentation.

## 2026-10-23 Overnight mode: parallel slices, entry gates narrowed (main.lead)

Tayo is away roughly 05:00 to 13:00Z and expects the mission done on return. At the advisor's relay, slices with no technical dependency run in parallel now. This supersedes the earlier decision to keep 07 A1 closed until slices 05 and 06 are accepted. New start conditions: 06 M1 after M0, 07 A1 after A0 (merged), 08 V1 after V0 (merged), U2b on core-impl-2 in files disjoint from ui-impl's open U3 rows, with `main` merged often. Acceptance items are never skipped. Each slice still needs its own gates and review, and slice acceptance still needs its listed evidence. Any seat stuck over 20 minutes gets a lead decision logged here, and reviewer turnaround target is 15 minutes. REVISIT: A2 depends on a real slice 06 evaluator and W-gates, so it cannot merge before those land.

## 2026-10-23 Slice 06 held-out set and slice 08 audio set method (main.lead)

Tayo cleared use of his real history for the 06 held-out set. Decisions for the researcher's extractor:
- Labelling: the extractor applies a written rubric to pair a situation with the owner's next recorded call, with a 10 percent second pass. Labels are mechanical, not model judgment of what he would want.
- Storage: redacted input text may be stored locally under `~/.hull-proof/slice06/` (0700), never in git. Only the extraction script and aggregate counts and metrics are committed.
- Scope: owner log first. Session jsonl is in scope only after a role-field check shows user turns can be identified. Any session matching a secret pattern is dropped whole. A smaller usable holdout is accepted over any leak risk.
- Split: holdout is 2026-10-20 onward, the rest is train or prompt material. Owner-log pairs after the dated cut fall in holdout, so a minimum-size check applies, see the 06 plan bar.
- Slice 08 uses public CC BY 4.0 OpenSLR speech (LibriSpeech test-clean and test-other, small fixed subset with hashes in a manifest) plus TTS speech. Common Voice stays out until its terms are confirmed. No Tayo voice. Downloads allowed for the small fixed subset only, into the local proof directory, not git.
REVISIT: small usable holdout may fail the 06 minimum-size bar. If so the 06 acceptance report must say so, not weaken the bar.

## 2026-10-23 Slice 06 source correction, labeller rules, polish wave 1 scope, cargo flock (main.lead)

- Tayo ruling: retain the 50 scorable-lineage holdout bar; the frozen holdout has 38 scorable lineages, grows from Hull's own journal only, and is re-scored at 50, with no further labeling.
- Slice 06 source: the advisor ruled that the first INSUFFICIENT result was a source bug, since the extractor read only journals and skipped session snapshots and Claude Code history. Those are now read, seat relays, system reminders, scheduled tasks and tool results are filtered, and secrets are redacted in place instead of dropping whole sessions. The 50 lineage bar is unchanged. Superseded metrics PRs were closed.
- Slice 06 labelling: a Codex model labels the holdout from the written rubric. The 10 percent agreement check must use a different model family (Claude after its rate limit clears, else Gemini). One model never checks its own labels. Nothing is marked provisional. Derived text stays local under the 0700 proof directory.
- Polish wave 1 scope: acceptance is the numeric targets graded natively on the current toolkit. Native drag and zoom is a named acceptance row of the toolkit migration (T2, gpui-pre 0.3.9), not a blocker for wave 1.
- Cargo slot: the cargo-gate flock itself serializes builds. A free flock with load under 60 is enough to start. Explicit release messages are courtesy only. Non-Hull builds do not count against the one-heavy-Cargo rule.
- A1 Core merged with its gate evidence taken from the pre-merge head, because the later main changes touched no Rust in its crates.
- U2b (#293) merged on the reviewer's and architect's exact-head OK and the designer's source-level verdict. The Mac screen was locked, so the native ellipsis capture is pending on unlock. If it fails then, it becomes a small fix PR. REVISIT: native confirm of the #293 roster ellipsis.
- mission-status plan ids may now carry a hyphenated suffix such as U3-W1, so PR #300 and later wave rows resolve. The sync script rejected them before.
- A2 scope follows the architect freeze: bounded eligibility and broker classification only, fail closed for Away non-ordinary effects, no evaluator trait or fake accepted evaluator until the slice 06 consumer and pins exist. This supersedes the earlier suggestion to build against a fake evaluator.
- A2 policy-revocation race and the W3b same-wake hold share one atomic Store admission seam, owned by core-impl after M1, frozen by the architect.
- Rust merges to main were held briefly while M1 (#321) published, so its exact-head gate was not invalidated by moving main.
- U3 wave 2 (#316) merged on reviewer and designer source verdicts. Native matrix and dark half are pending screen unlock, Increase Contrast is owner-present. A failed native row becomes a small fix PR.
- Quality bar lives in the mission: slices 04 to 08 each gain a mini-requirement that every screen and flow they touch matches Zed and Zeron quality, judged by the designer running the signed build. Slice 03 is reopened for its UI. Designer gaps become plan items in the owning slice.
- Reference rule: before building any UI piece, read how the reference apps in ~/.openrig/workspace/reference build it (zed, zeron, gpui-component, hummingbird, tty7, arbor, zedis, sonora, waku, runner). Learn only, no import or copy, except gpui-component and gpui-kit which are our UI library. PR bodies name the files learned from. Recorded in docs/CONVENTIONS.md.
