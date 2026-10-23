# Slice 08 implementation plan

<!-- mission-status:start -->
## Generated plan delivery status

Done means all listed delivery PRs merged. It is not proof-contract acceptance. Unmapped items remain open.

| Plan item | State | Delivery PRs |
|---|---|---|
| V0 | done | #170, #195, #256, #261, #280, #296, #298, #312 |
| V1 | done | #307, #320 |
| V2 | open | none recorded |
| V3 | open | none recorded |
| V4 | done | #204, #215 |
| V5 | open | none recorded |
| V6 | open | none recorded |
<!-- mission-status:end -->

Design owner: design.architect. Routing and merge owner: main.lead. Date: 2026-10-22. Planning only. [SPEC](SPEC.md) and [GOAL](../../../../GOAL.md) remain acceptance authority. Proposed symbols/test paths below are not existing APIs or passing evidence.

## Scope and entry gate

Ship built-in push-to-talk dictation into Hull's text inputs, including the decision inbox, with visible capture, cancellation and editable transcript review. Voice inserts text. It does not submit messages, answer decisions, approve tools or acquire terminal input authority. Implementation starts only after slice 07 is accepted. Engine evaluation and design planning may precede that gate, but no product integration starts from this plan alone.

Interpret any input as every editable Hull text destination, not OS-wide dictation into other applications. V0 inventories actual fields and records this boundary with the lead before implementation. Terminal input, if offered, must use the existing protected human-input lease and explicit delivery path, never keyboard injection or automatic command execution. No speech output, always-listening assistant, wake word, background microphone service or new agent harness.

[ADR 0006](../../../../docs/adr/0006-native-dependencies-and-voice.md) accepts Rust-owned orchestration with isolated native inference dependencies, not an assertion of pure-Rust transitive code. The owner selects local sherpa-onnx with Parakeet v3 after explicit model-download consent, Apple SpeechAnalyzer behind the same trait, and a separately opted-in cloud realtime adapter. Implement the selected paths without a timebox-then-drop clause. Selection is not backend acceptance. Text input remains available without a model, permission or microphone. Local first means prefer a measured local backend where quality allows, not silently upload when it fails. The cloud adapter requires separate explicit configuration, authority and disclosure before audio leaves the device. It is never selected automatically after local failure.

## Evidence and design direction

Use [voice research](../../../../docs/architecture/voice.md), inspected 2026-10-21. These pinned examples establish candidate capabilities, not latency, accuracy, packaging quality or current version selection. V0 refreshes primary documentation and license/MSRV/build checks before adopting an engine or capture package.

| Source | Applicable lesson and limit |
|---|---|
| [Candle Whisper at 12bb5d1](https://github.com/huggingface/candle/tree/12bb5d1f6350f4ea9827d9086f213feec1f0af6a/candle-examples/examples/whisper), Apache-2.0 | Rust local inference candidate. An example is not a complete streaming microphone product or a model redistribution grant. |
| [Official sherpa-onnx Rust examples at a63f821](https://github.com/k2-fsa/sherpa-onnx/tree/a63f82130d91d99a23a43f346104706881b31ff/rust-api-examples), Apache-2.0 | Streaming/offline candidate behind native bindings. Do not adopt the deprecated sherpa-rs wrapper. |
| [Canonical whisper-rs](https://codeberg.org/tazz4843/whisper-rs), Unlicense | Alternate native Whisper binding for comparison if measured candidates miss requirements. Do not call a Rust wrapper pure-Rust inference. |
| [CPAL at 68f6f75](https://github.com/RustAudio/cpal/tree/68f6f752b2941ab101e2d7d67fe3f1caa67d9eaf), Apache-2.0 | Capture/device discovery only, not ASR. Keep callback work bounded and inference off the UI/audio callback. Exact version remains V0's decision. |
| [Jcode capture at pinned 9aad73a](https://github.com/tayoonabule/jcode/blob/9aad73a2ce973c0c9e3be575b6e77cad317b5055/crates/jcode-voice/src/streaming_capture.rs), MIT | Study reachable capture/resampling seams, not the nonexistent jcode-base voice path. Jcode is study-only under DECISIONS.md: do not copy or adapt its code. Implement Hull-owned capture behavior independently. |
| [Once capture, Mobbin](https://mobbin.com/screens/ea56961f-6e2c-4262-a5a2-572e403418e2) | Previously inspected visible recording, cancel and destination pattern. It is mobile voice messaging, not desktop dictation. V4 must additionally inspect Wispr Flow and Dots directly and record actual source/date/Mobbin URLs before claiming the SPEC comparison. |

No latency or WER baseline exists in this research. Do not label a backend best without V0's target-machine comparison. Engine and weight licenses are separate. No paid signup, cloud request or model download is authorized by this documentation PR.

## Required behavior contracts and selection gate

V0 publishes exact owner-acknowledged capture/transcription/insertion interfaces and a short selection record before V1/V2. Prefer the smallest replaceable Rust seam within the existing app/runtime shape, not a service or new crate by default.

- Separate capture/device handling, resampling/chunking, inference and draft insertion. A session has stable identity, destination identity/revision, bounded audio duration/bytes and cancellation. Capability probing and startup never begin capture. Freeze concrete buffer/timeout limits against the benchmark before implementation, not arbitrary numbers in this plan.
- Capture starts only on an explicit press/action; release stops capture, not submission. Lost focus/key-up, app deactivation, device disconnect and shutdown terminate capture visibly and safely. Partial recognition is provisional, never inserted repeatedly as final text or sent to an agent.
- State transitions distinguish ready, recording, transcribing, reviewable draft, cancelled and typed unavailable/error. Permission denied, no device, missing/corrupt model and busy inference are not empty success. Repeated shortcut events cannot create overlapping microphones or duplicate insertion.
- Bind insertion to the destination present at capture start and its current revision. Focus changes, deleted target, changed inbox request/occupant or concurrent edits require explicit review/reselection, not insertion into whichever field is now focused. Preserve existing user text and selection with one undoable edit. Dictation remains an ordinary draft under the input's existing permission/answer revision rules.
- Use bounded short-lived PCM and avoid raw audio/transcripts in diagnostics. No audio retention by default. If temporary storage is unavoidable, define cleanup on cancel/error/shutdown and next-launch cleanup after crash. Saving audio is a separate explicit opt-in. Model downloads require consent, size/checksum/license disclosure and recoverable cancellation. Missing assets never trigger a hidden download or upload.
- Local inference stays off the UI thread and audio callback; cancellation cannot keep an invisible microphone active. Define supported sample formats/device switching, backpressure and resource release. Keep engine cancellation limitations visible, while promptly stopping capture and discarding stale results by session identity.
- Use a fixed, consented/licensed test corpus with verbatim references, languages/accents, quiet/noisy conditions and short/long/domain-specific utterances. Freeze corpus, normalization, candidate model/checksum/settings and acceptance targets before scoring. Report word error rate, raw and normalized examples, first-partial and final-after-release latency, cold/warm model load, RSS/CPU/energy, cancellation and failures on named supported hardware. Do not conceal misses with pooled averages or remove difficult samples after results.
- Select from at least a Rust implementation and one allowed native candidate, measuring identical audio/settings where comparable. This comparison follows ADR 0006's Rust-owned interpretation of SPEC item 1, not a claim that native inference is pure Rust. Record numeric acceptance targets in DECISIONS before measurements. If neither meets agreed quality/latency, document the miss and keep text usable rather than declaring a winner by repository popularity. Any cloud option is separately consented and its network/privacy boundary tested.

## Owners, PR boundaries and dependency waves

Proposed paths can be replaced by smaller existing modules after V0 acknowledgment. Update ownership before overlap. V2's platform path and exclusive owner must be frozen in V0 before implementation starts. Core owner serializes root dependency/lockfile and provenance changes. No audio bytes go into operational SQLite unless an explicitly approved retention feature requires it.

| Task / wave | Owner and exclusive files | Deliverable and dependency | Acceptance before merge |
|---|---|---|---|
| V0 / planning gate | design.architect: `docs/architecture/voice.md`, this PLAN; core.qa: `docs/qa/voice-benchmark.md`; main.lead: `DECISIONS.md` | Inventory Hull inputs, freeze interface/privacy/limits and fixed corpus/targets; run scoped candidate evaluation and record engine/model/license selection. Depends accepted architecture, product code waits for slice 07. | Reproducible target-machine cold/warm comparison, current primary-source/license pins and owner ACK. No unmeasured best claim or implicit cloud fallback. |
| V1 / 1 | core.impl: minimal shared types and dependency integration in `crates/core/**`, root manifests/lockfile/provenance | Session/destination/capability/result types only where shared; integrate selected audited dependencies. Depends V0 and entry gate. | Serializable typed boundaries where needed, model/engine licenses separate, reproducible clean build and no startup capture/download. Do not add Store schema for ephemeral PCM. |
| V2 / 2 | core.impl-2: agreed capture/transcriber implementation under existing `crates/runtime/**` or app platform module, exclusive path frozen V0 | Bounded capture, resampling, selected engine, session cancellation and cleanup. Depends V1. If capture belongs in app, hand that path to ui.impl rather than edit concurrently. | Real microphone and fixed-audio engine runs, format/device changes, no-device/denied permission, overflow/backpressure, cancellation and resource release. Fixtures do not replace hardware proof. |
| V3 / 3, serial | core.impl-2: same agreed engine files after V2 | Model availability/install verification only if required, error recovery and opt-in download flow through existing services. Depends V2. Can be folded into V2 if small. | Missing/corrupt/checksum failure, cancelled install/restart cleanup, offline operation and no hidden upload; package/model assets reproducible. |
| V4 / planning then 1 | design.designer: `docs/design/slice-08-voice.md`, slice `proof/visual-review.md` | Research Wispr Flow/Dots and Mobbin; visible recording/destination, cancel, review and insertion states in accepted shell. Draft informs V0; finish before V5. | Dated references and Mobbin URLs, keyboard/VoiceOver, both themes, minimum-size/error/privacy states and no accidental submit. Comparative UX claims tied to inspected evidence. |
| V5 / 4 | ui.impl: `crates/app/**` excluding any explicitly delegated V2 platform path | Push-to-talk and dictation across inventoried Hull inputs including inbox, editable review, destination conflict and undo. Depends V2/V3/V4. | Real native microphone-to-draft path in each input class, keyboard-only release/cancel/focus loss, stale inbox/target, existing text preservation, no terminal injection or auto answer. |
| V6 / 5, matrix drafted earlier | core.qa: agreed product acceptance tests, `docs/qa/slice-08-acceptance.md`, corpus manifest/benchmark results and slice proof excluding designer review | Independent fixed-corpus measurement, privacy/resource check, native demo/screenshots and release packaging. Depends integrated V1-V5. | Record exact build/model/checksum/hardware/settings and all samples, including failures. Compare against V0's frozen targets and V4's reference criteria, not a unit-test count. |

## Frozen V1 implementation boundary

The [shared voice types and Transcriber signatures](../../../../docs/architecture/voice.md) freeze V1's source contract. core.impl-2 owns V1 after U2b by the lead's current assignment. Backend integration and native acceptance remain V2/V3 obligations, not proof supplied by this documentation.

## Acceptance matrix

These are future product checks, not passing results. Follow the current [test plan](../../../../docs/qa/test-plan.md), local merge gates and main CI backstop. No new one-off process CI guard. Preserve raw measurements and consented corpus references without committing private recordings.

| SPEC requirement | Real acceptance path | Failure and integration coverage |
|---|---|---|
| 1. Built-in best measured Rust option, local first | V0 compares candidates on fixed audio/hardware; V6 repeats selected backend in release app offline and records quality/resources, licenses and packaging. | Model missing/corrupt, unsupported hardware, permission/device errors, cold start and long utterance; cloud never silently selected. Report unmet targets honestly. |
| 2. Push-to-talk into any input including inbox | Inventory-backed native walkthrough records real microphone capture, release, transcript review/edit, one undoable insertion and explicit user submit in each Hull text-input class. | Held/repeated shortcut, focus loss, target revision change, concurrent text edit, permission revocation, device switch, cancel mid-capture/inference, empty/clipped/oversize audio, shutdown/crash cleanup. No stale-result insertion or operational auto-submit. |
| 3. Wispr Flow/Dots comparison | Designer reviews actual recording, destination clarity, cancellation, correction, keyboard and accessibility against dated inspected references and Mobbin board. | Empty/error/denied/model-install states, both themes, reduced motion, minimum window and VoiceOver. Screens alone cannot prove latency or audio privacy. |
| Proof contract | Publish fixed-test latency/accuracy tables and raw result references, native demo and reviewed screenshots; independent review, merged PRs, decisions and main CI green. Merger runs mission-status. | Separate fixture tests from hardware, measured properties from inference, and delivered plan rows from accepted proof. Document unsupported inputs/engines rather than omit them. |

## Completion and handoff

Lead accepts only against the frozen corpus/targets, measured supported hardware, real inbox dictation and independent native UX review. Voice is optional input, never a prerequisite for work or authority. Plans and documentation do not claim that engine selection, downloads, benchmarks or consent have already occurred.
