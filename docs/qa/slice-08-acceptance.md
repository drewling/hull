# Slice 08 V1/V6 voice acceptance plan

**Plan items:** 08-voice/V1 and 08-voice/V6
**Status:** ahead-of-code acceptance plan only. No engine comparison, audio run, model download, consent, or product acceptance is claimed.
**Source basis:** `missions/hull-v1/slices/08-voice/SPEC.md` and `PLAN.md` at `12344016ba87c8149d627eea62bde640e72c23bc`; [ADR 0006](../adr/0006-native-dependencies-and-voice.md), [V0 benchmark plan](voice-benchmark.md), and [voice research inputs](../research/voice-benchmark-inputs.md) remain the applicable source records. If they conflict, SPEC/DECISIONS and owner-approved V0 targets control.

## Entry gates

- V1 starts only after V0 freezes shared types, interfaces, dependency/license/MSRV decisions, bounded PCM/session behavior, supported destinations and error semantics. Voice product integration waits for slice 07 acceptance. V6 waits for integrated V1-V5 and the inventory-backed native app path.
- Do not invent API names, numeric latency/quality/resource thresholds, sample-rate/byte caps, or device support in this plan. Record the exact owner-approved values and corpus/model/settings revision before collecting scored measurements. If a target is not frozen, the corresponding result is blocked, not a pass.
- Keep private/consented audio local and access-controlled. No Tayo voice in synthetic fixtures. Public sets or explicitly permitted non-owner voices may be used only under their actual dataset terms. Do not commit raw recordings, transcripts, credentials, or private corpus rows. Preserve aggregate results and an authorized manifest/reference only.
- For every run record candidate SHA, macOS version, hardware/architecture, toolchain/profile, dependency/model/checksum/license revisions, input device/format, settings, power/load state, exact command, corpus revision, all sample IDs or protected reference IDs, and raw result location. Separate fixture, public-set, permitted human, hardware and native walkthrough evidence classes.

## V1: shared types and dependency integration

V1 is a Core/dependency boundary check, not microphone-to-text acceptance. On the merged candidate:

| Check | Path and input | Required observation | Failure cases / boundary |
|---|---|---|---|
| Shared session/result types | Exercise actual public shared types through their serialization boundary where serialization is required. Construct session identity, destination identity/revision, capability, bounded result and typed unavailable/error states. | Stable identity and explicit state are preserved; destination/session linkage survives round-trip; failures are not encoded as empty success. | Invalid revisions, malformed payloads and unknown/unsupported states reject safely; secrets/audio do not appear in Debug/errors. Do not add serialization to ephemeral values without an approved need. |
| Dependency/license audit | Inspect the final resolved dependency graph/lockfile and native build/package artifacts against V0 and ADR 0006. | Exact versions, target platforms, feature flags, MSRV/build requirements, engine license and weight/model license are separately recorded; native build inputs are reproducible and approved. | Whisper weight/license disagreement or other unresolved redistribution terms blocks packaging/selection; wrapper language does not imply pure-Rust inference. No network download during ordinary startup/build unless explicitly authorized. |
| Clean build / offline behavior | Build the real app/runtime product target from a clean checkout using the frozen toolchain and documented native dependency path; repeat offline where V0 requires it. | Reproducible build completes with only declared/pinned inputs; no startup capture, permission prompt, model download, audio upload, or hidden provider selection. | Missing native library/model, unsupported architecture and offline mode produce explicit unavailable diagnostics without disabling text input. No Store schema for ephemeral PCM. |
| Boundary non-effects | Launch the actual app and inspect startup, then exercise text-only path with voice unavailable. | No microphone capture until explicit user action; text entry remains usable without permission/device/model. | Denied permission, no device, absent/corrupt model, or dependency initialization failure is visible and non-destructive; no silent cloud fallback. |

Required evidence: public API/build observations, resolved dependency/license inventory, redacted build logs, and artifact/package inspection. Unit serialization tests alone do not satisfy clean product build or startup/no-capture checks.

## V6: fixed-corpus measurement, privacy, resources, and release package

Run only after V0 has frozen corpus, references, normalization, candidates, model/checksum/settings, supported hardware and numeric acceptance targets. V6 reruns the selected backend through the release application path, offline for local mode. It does not choose a winner retrospectively.

### Measurement protocol

1. Freeze corpus manifest and protocol before scoring: approved corpus/source/license and consent scope, language/voice/noise/domain/length strata, verbatim references, normalization rules, deterministic sample order, backend/model/checksum, decode settings, and target thresholds. Hold corpus and model revisions fixed across candidates. Do not remove hard/error samples after seeing results.
2. Feed the identical fixed audio samples to each comparable candidate/settings through the real selected transcription interface. Include quiet/noisy, short/long, supported languages/accents, domain terms, clipped/empty/oversize, silence, device/format change and cancellation cases. Mark unsupported combinations explicitly.
3. Report each sample outcome, including failures and abstentions. Calculate word error rate with frozen normalization, and retain redacted raw/normalized examples only when permitted. Report per-stratum values and counts as well as aggregate, not only a pooled mean. Report no result as zero when unavailable.
4. Measure end-to-end first-partial latency and final-after-release latency; distinguish cold model-load/startup from warm transcription. Preserve timestamps and sample-level observations. Record the agreed percentile/statistics only after V0 decides them, and show range/variance and number of samples.
5. Measure RSS, CPU and energy using the agreed target-machine protocol, including app/coordinator and inference child separately where applicable. Record warm/cold conditions, measurement tool/version, settle interval, sample count, process IDs and errors. Do not claim energy/resource success from binary size or synthetic fixtures.
6. Execute the release app with network unavailable for local mode and confirm no hidden upload/fallback. Separately test any explicitly enabled cloud path only with separate consent/configuration and disclosure; cloud evidence is not evidence for local-first acceptance.
7. Inspect the shipped package: architecture/OS compatibility, linked native libraries, model assets and checksums, licenses/notices, installation/update/removal behavior, missing/corrupt asset recovery, and offline startup. Confirm no unapproved model download, raw-audio retention or transcript logging.

### V6 acceptance matrix

| Property | End-user/production path | Required negative and integration coverage |
|---|---|---|
| Quality and latency | Release app, fixed corpus, selected real backend, pinned hardware/settings; measure dictated draft from explicit press/release through final editable text. | Every sample including failures; cold/warm; noisy/long/domain-specific; cancellation; missing model; unsupported device; report misses against frozen V0 targets without changing corpus or threshold. |
| Privacy and authority | Exercise press-to-talk in each inventoried Hull text input including inbox; inspect local retention, logs, network and final draft behavior. | Permission denied/revoked, no device, cancel during capture/inference, app deactivation/shutdown, stale target/revision, focus change, notification/inbox change; no stale insertion, auto-submit, auto-answer, terminal injection, hidden upload, or raw audio in logs. |
| Resource and lifecycle | Actual release app under documented repeatable host conditions; collect cold/warm and sustained-session samples. | Backpressure, device switch, long input, concurrent/repeated shortcut, cancellation cleanup and shutdown/crash cleanup; report unavailable instrumentation as blocked. |
| Packaging and offline | Install/launch the actual release artifact on each declared supported hardware/OS cell; verify assets and dependency closure. | Missing/corrupt/checksum mismatch, offline first launch, upgrade/removal, native library load failure and license notice review. Text remains usable when voice assets are unavailable. |
| User-visible operation | Native keyboard/pointer walkthrough observes recording, stop/release, review/edit, one undoable insertion, explicit submit by the user. | Empty/error/denied/install states, both appearances, minimum window, VoiceOver, focus loss, target conflict and concurrent edit; screenshots/recording paired with test run identity. |

### V6 report and decision

Publish a machine-readable sample table and aggregate report with protected corpus references, all errors/failures, quality/latency/resource metrics, package audit, and a redacted native walkthrough index. Compare only against targets and UX criteria frozen in V0/V4. Record limitations, unsupported cases and any target misses. Independent review and lead acceptance are required; measured latency/accuracy, privacy checks, packaging, and UX review are separate acceptance rows. A green CI suite, synthetic/TTS mechanics, or a benchmark-only binary does not establish the release-app proof contract.

No external paid request, model download, or new consent is authorized by this document. Missing consent, corpus, frozen target, hardware, instrumentation, or release path is a named blocker. This plan records future acceptance, not a completed benchmark.
