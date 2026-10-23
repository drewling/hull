# Slice 08 voice benchmark plan

Status: **planning only**. This file defines how to measure candidates; no engine or model is selected, no numerical acceptance target is approved, and no benchmark, microphone run, model download, cloud request, or live-provider call has been performed.

Plan item: `08-voice/V0`.

## Authority and scope

- [Slice 08 SPEC](../../missions/hull-v1/slices/08-voice/SPEC.md) and [GOAL.md](../../GOAL.md) define what the product must prove.
- [Slice 08 PLAN](../../missions/hull-v1/slices/08-voice/PLAN.md), especially its V0 selection gate and acceptance matrix, supplies the required benchmark dimensions and safety boundaries.
- [Voice research](../research/voice.md) and [ADR 0006](../adr/0006-native-dependencies-and-voice.md) identify candidates and architecture constraints, not measured winners.
- [Slice 05 PLAN](../../missions/hull-v1/slices/05-doing-the-work/PLAN.md), especially its W1 acceptance row and integrated matrix, is the format reference for traceable cases: setup and real boundary, expected observation, and adversarial/failure evidence. Slice 05 workflow behavior is not imported into voice acceptance.
- [Hull test plan](test-plan.md) defines fixture, integration, hardware-smoke, and per-PR evidence boundaries used here.
- The merged V0 planning PR #170 added the Slice 08 PLAN only. It did not record a benchmark result, freeze a model, or add a separate voice architecture/selection record. PR #200 merged the candidate-source research to main (merge commit `db85517`); those pins and license notes remain attributed research, not a merged selection decision or independent QA verification.

This plan covers a fixed-audio candidate comparison and the supporting capture/resource/privacy checks needed before selecting a backend. It does not claim end-to-end dictation is implemented. The product boundary is push-to-talk speech input into editable Hull text destinations, including the decision inbox. Voice never sends a message, answers a decision, approves a tool, runs a command, or acquires terminal-input authority.

## V0 decisions required before scoring

The owners must record and acknowledge these values before collecting candidate scores:

1. **Destination inventory and interfaces:** enumerate actual editable Hull destinations and the public capture, transcription, cancellation, destination/revision binding, and draft-insertion interfaces. The current `crates/app/src` inventory does not establish a complete voice-input surface, so do not infer one from the future SPEC. Include inbox destinations explicitly.
2. **Target hardware and supported formats:** name supported Mac models, OS/build profile, microphone/device set, sample formats, channels, rates, and resampling configuration.
3. **Corpus and normalization:** freeze licensed/consented corpus manifest, reference transcript source, language/accent/noise/duration/domain strata, text-normalization rules, and handling of disfluencies, punctuation, casing, and numerals. Keep verbatim and normalized outputs available for comparison.
4. **Candidate and model pins:** use the candidate source pins and crate metadata below as an initial research shortlist, then review/approve them. Before use, freeze dependency versions, license, MSRV/build/package requirements, exact model/weight license, model revision and checksum, tokenizer/assets, quantization, and inference settings. Engine license and weight license are separate decisions. The available Whisper weight sources conflict, so no Whisper checkpoint is approved for use until the owner resolves the exact checkpoint's terms.
5. **Acceptance targets:** put numeric quality, latency, resource, and cancellation thresholds in `DECISIONS.md` before running the benchmark. This plan intentionally supplies no invented thresholds.
6. **Run protocol:** freeze repetition count, warmup/cold-start definition, measurement windows, summary statistics, failure handling, and output artifact layout. Preserve every sample and failure; do not discard outliers or hide strata in a pooled average.

Candidate shortlist from the existing research, not a selection: Candle Whisper as a Rust inference candidate; official sherpa-onnx Rust API examples as a native-runtime candidate; canonical whisper-rs as an alternate comparison if needed. The following initial pins and metadata are reported in `docs/research/voice-benchmark-inputs.md` (initial source commit `d4c8721`); PR #200 merged candidate-source research to main at `db85517`. They remain research inputs, not a model selection or benchmark result:

| Candidate | Reported source pin / package | Reported engine license and MSRV | V0 status |
|---|---|---|---|
| Candle Whisper | `huggingface/candle` `12bb5d1f6350f4ea9827d9086f213feec1f0af6a`; `candle-core` 0.11.0 | MIT OR Apache-2.0; MSRV not declared | Initial Rust-inference candidate only; checkpoint/weight terms still require a decision. |
| Official sherpa-onnx Rust API | `k2-fsa/sherpa-onnx` `a63f82130d91d99a23a43f346104706881b31ff1`; `sherpa-onnx` 1.13.8 | Apache-2.0; MSRV not declared | Native runtime, not pure Rust. Research notes examples may download model files; V0 must pin assets and disable implicit downloads. Model licenses were not checked. |
| whisper-rs alternate | Codeberg `tazz4843/whisper-rs`; crate 0.16.0 | Unlicense; MSRV not declared | Native whisper.cpp bindings; GitHub mirror reported archived. |

**Whisper weight-license conflict, unresolved:** PR #200 reports that the upstream OpenAI Whisper README says code and weights are MIT, while Hugging Face cards for `openai/whisper-base` and `openai/whisper-tiny.en` list `apache-2.0`. These are conflicting source claims, not a license determination. Pin the exact checkpoint, identify the source/version of its terms, and obtain owner acceptance before downloading or using weights. Engine/package licensing does not settle model-weight licensing. PR #200 also reports `sherpa-rs` 0.6.8 as deprecated and excluded in favor of the official bindings.

Revalidate the candidate pins, sources, licenses, MSRV, build, model terms, and packaging at V0 execution. The interim architecture permits Rust-owned orchestration with isolated native inference. Do not call a binding pure-Rust inference.

## Fixed-corpus manifest

Create a versioned manifest before scoring. Each entry should have:

| Field | Required record |
|---|---|
| Sample identity | Stable non-personal ID and corpus revision |
| Rights | Consent/license and allowed evaluation use; exclude private recordings without explicit approval |
| Audio identity | File path outside the repository where necessary, cryptographic checksum, duration, channels, sample rate, encoding and clipping/peak metadata |
| Speech strata | Language, consented accent/dialect description, quiet/noisy condition, short/long class, and domain-specific vocabulary tag where applicable |
| Reference | Verbatim reference transcript source plus separately derived normalized reference |
| Reproducibility | Capture or fixture provenance, preprocessing/resampling settings, and any exclusions with a reason recorded before scoring |

Use the same immutable sample set and preprocessing for each candidate where the candidate accepts the same audio format. If a candidate needs a conversion, record it and do not compare unlike inputs as if identical. Do not commit corpus audio unless rights explicitly permit redistribution. Store private corpus and recordings outside operational SQLite and ordinary logs.

A small pinned mechanics-only synthetic set is available at [voice V0 fixtures](fixtures/voice-v0/README.md), with three committed en-US TTS WAVs and hashes. It is suitable as repeatable fixed-audio input when a candidate boundary becomes available, but it is not the full V0 corpus: it has no noise/accent strata, no engine result, no WER/latency/resource measurement and no candidate-selection authority. Review voice-asset redistribution rights before publishing these fixtures outside the repository.

## Measurement definitions and protocol

### Accuracy

For each utterance retain the raw hypothesis and a separately normalized hypothesis. Compute word error rate as `(substitutions + deletions + insertions) / reference word count` for each sample and for each frozen language, accent, noise, length, and domain stratum. Include the aggregate only alongside the per-sample and per-stratum results. Report empty output, timeout, decode error, and unsupported input as failures, not as zero-error samples. Publish representative raw and normalized examples with the corpus rights respected.

### Latency

Record monotonic timestamps for:

- cold model/engine initialization, including asset load;
- warm model readiness before a sample;
- push-to-talk/capture start;
- first partial result, if the candidate supports partials;
- push-to-talk release;
- final stable transcript availability.

Report first-partial latency from capture start and final-after-release latency from release to final stable transcript. State explicitly when a candidate has no partial output. Keep cold and warm runs separate. Freeze repetitions, warmup, and summary statistics in the V0 decision record. Never turn a missing partial into an invented zero.

### Resources

On each named supported machine, record baseline and workload RSS, CPU utilization/time, and energy or power measurement method, including the measurement window and tool/version. Keep idle/capture/transcription phases distinguishable where the tool supports them. Record build profile, binary size and model/asset size separately; binary size is not a substitute for runtime memory or energy. Avoid attributing system-wide background activity to the candidate without documenting the method.

### Capture, cancellation, and failure observations

Fixed-audio engine scoring does not replace microphone and production-boundary checks. The test matrix below separates fixture evidence from macOS hardware evidence. Capture must begin only after explicit push-to-talk. Release ends capture and starts finalization; it does not submit. Cancellation, focus loss, app deactivation, device disconnect, shutdown, and stale destination revision must stop capture or discard stale results visibly. Partial hypotheses are provisional and cannot be inserted repeatedly as final text.

## Requirement-to-check matrix

These rows are planned checks, not passing evidence. Run deterministic fixtures and adapter tests first, then the explicitly documented macOS manual smoke. Every report must mark evidence as `fixture`, `local hardware`, or `native app`; a fixture cannot substitute for microphone, packaging, or UI evidence.

| ID / requirement | Setup and real boundary | Required observation | Failure/edge coverage |
|---|---|---|---|
| V0-1 Destination and interface inventory | Inspect the accepted native app and Runtime/API surfaces before implementation; inventory each editable Hull field and inbox response field. | Each destination has a stable identity/revision contract and an explicit draft-only insertion path; missing surfaces are recorded as blockers. | Do not claim “any input” from a partial inventory. Terminal and other OS applications are outside the insertion scope. |
| V0-2 Candidate build and provenance | Clean, pinned build of each candidate on the named target; record source revision, features, licenses, MSRV, model revision/checksum, settings, packaging and asset sizes. | Reproducible candidate artifacts and separately reviewed engine/model rights; no candidate is labeled selected before V0 approval. | Build failure, unsupported hardware, missing/corrupt model, license or redistribution ambiguity, checksum mismatch, and offline start. No hidden model download. |
| V0-3 Fixed-corpus quality | Run identical frozen audio through each candidate's Rust-owned transcriber boundary and retain per-sample hypotheses. | Raw and normalized transcripts, per-sample WER, per-stratum WER, and aggregate result map to the immutable manifest. | Empty/clipped/oversize audio, difficult accent/noise/domain terms, timeout, decode error, and missing output remain visible failures. No post-result corpus pruning. |
| V0-4 Cold/warm responsiveness | Measure the same candidate/model on named hardware using the frozen cold/warm protocol and monotonic timing points. | Cold load, warm readiness, first partial, and final-after-release measurements are separated and compared with approved targets. | No partial support is labeled unavailable, not zero. Include short and long utterances, slow model load, and timeout. |
| V0-5 Resource use | Profile named Apple Silicon hardware under recorded OS, build profile and measurement window. | RSS, CPU, and energy/power method and results are reported per candidate and workload phase. | Include idle baseline and run failures; state tool limitations and uncertainty. Do not compare unlike hardware or replace workload numbers with binary/model size. |
| V0-6 Real capture and format handling | Authorized macOS manual smoke with physical microphone, then accepted capture boundary; use recorded sample format/device configuration. | Visible recording state, bounded buffers, supported format/resampling behavior, and prompt resource release after stop. | Permission denied, no device, device/route switch, 44.1/48 kHz stereo conversion where supported, overflow/backpressure, empty/clipped/oversize input. Do not start capture at startup or capability probe. |
| V0-7 Cancellation and stale-result fencing | Fixture-controlled cancellation tests plus hardware smoke during capture/inference, using stable session and destination revision. | Cancel/release/focus loss/deactivation/disconnect/shutdown stop capture, discard stale partial/final results, and never insert twice. | Repeated shortcut, lost key-up, overlapping session attempt, target removed/focus changed/revision changed, late result after cancellation. No fixed sleep as a synchronization barrier. |
| V0-8 Privacy and offline behavior | Inspect logs/temp-file lifecycle and run without network/model assets; test any separately consented cloud option only after an explicit later authorization. | No raw PCM or transcript in operational diagnostics by default; temporary audio is bounded and cleaned on success, cancel, error, shutdown and next-launch recovery. Text remains usable without voice. | Missing/corrupt assets, offline mode, denied permission and crash residue never trigger silent upload or hidden download. Cloud fallback requires separate explicit configuration, disclosure and consent. |
| V0-9 Draft insertion contract | Once production APIs exist, exercise the native app path for each inventoried destination. | One undoable edit preserves existing text and selection, remains an ordinary editable draft, and requires the user's normal explicit submit/answer action. | Concurrent edit, inbox request/occupant change, stale destination, focus change, duplicate final, and cancel must not insert into the wrong field or auto-submit. |

## Run record and selection gate

For every candidate/run, record:

- candidate repository SHA and clean/dirty state; exact command and exit code;
- Rust toolchain, OS version/build, machine/chip/memory, power state, and measurement tools/versions;
- engine/dependency/features, model and weight license, model revision/checksum, tokenizer, quantization and inference settings;
- corpus revision/checksum and per-sample status; all transcript and metric artifacts;
- cold/warm run protocol, repetitions and timing/resource windows;
- raw and normalized accuracy by sample/stratum, latency, RSS, CPU, energy/power, cancellation and failure outcomes;
- evidence class (`fixture`, `local hardware`, `native app`), reviewer, artifact locations, and limitations.

Compare at least one Rust implementation and one allowed native candidate on identical inputs/settings where technically comparable. Select only after the agreed numeric targets, corpus, environment and method have been frozen and the measured report is reviewed. If no candidate meets the approved quality/latency targets, record the miss, keep ordinary text input usable, and do not silently select cloud fallback. A cloud option is a separate privacy/authority decision, not a benchmark escape hatch.

No benchmark values or selection are asserted by this document. No microphone, model download, cloud service, or live run was used to write it.
