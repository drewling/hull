# Voice

Checked 2026-10-21 UTC for GOAL.md requirement 12. Scope here is push-to-talk speech input/transcription, not voice output. FFI/native inference is permitted by lead's 2026-10-21 interim call. Own orchestration stays Rust. Put engines behind a replaceable Rust trait and retain a fallback. This is research, not that final ADR.

## Current OSS examples

| Example | Verified evidence, date and licence | Trade-off |
|---|---|---|
| [Candle Whisper](https://github.com/huggingface/candle/tree/12bb5d1f6350f4ea9827d9086f213feec1f0af6a/candle-examples/examples/whisper), Apache-2.0 | [README](https://github.com/huggingface/candle/blob/12bb5d1f6350f4ea9827d9086f213feec1f0af6a/candle-examples/examples/whisper/README.md), repo commit 2026-10-14, fetched 2026-10-21. Rust implementation, multilingual/offline Whisper example. | Strong candidate when strict Rust implementation matters. README proves an example, not shipped macOS latency, streaming microphone UX or model-license portability. Hardware backends/dependencies still need audit. |
| [whisper-rs](https://codeberg.org/tazz4843/whisper-rs), Unlicense | Current canonical project README fetched from Codeberg 2026-10-21; [API docs](https://docs.rs/whisper-rs/). Maintainer moved it from GitHub and continues there. | Established Rust bindings to whisper.cpp; optional Metal feature. Native C++ inference under Rust bindings, so not a pure-Rust engine. Github copy says migrated and should not be cited as active upstream. |
| [Official sherpa-onnx Rust API](https://github.com/k2-fsa/sherpa-onnx/tree/a63f82130d91d99a23a43f346104706881b31ff1/rust-api-examples), Apache-2.0 | [Rust examples](https://github.com/k2-fsa/sherpa-onnx/blob/a63f82130d91d99a23a43f346104706881b31ff1/rust-api-examples/README.md), commit 2026-10-21, fetched same day. Examples include streaming microphone ASR, Whisper, Zipformer and multilingual models. | Rich streaming/offline ASR coverage and microphone examples. Inference uses sherpa-onnx native runtime, not pure Rust. Prior `sherpa-rs` crate explicitly marks itself deprecated and says use these official bindings; do not start on the deprecated wrapper. |
| [CPAL](https://github.com/RustAudio/cpal/tree/68f6f752b2941ab101e2d7d67fe3f1caa67d9eaf), Apache-2.0 | [README](https://github.com/RustAudio/cpal/blob/68f6f752b2941ab101e2d7d67fe3f1caa67d9eaf/README.md), commit 2026-10-20. | Low-level audio-device discovery and CoreAudio capture on macOS; no speech recognition. Pair with one engine behind the Hull audio/transcription seam. |

The previously inspected local-only jcode revision `bbdca493d97f6473b71a248764d13bc9c9b803fb` is not the source baseline. At the pinned owner-fork baseline [`9aad73a2ce973c0c9e3be575b6e77cad317b5055`](https://github.com/tayoonabule/jcode/tree/9aad73a2ce973c0c9e3be575b6e77cad317b5055), the cited `crates/jcode-base/src/voice.rs` path does not exist. The closest reachable committed sources are [`crates/jcode-voice/src/streaming_capture.rs`](https://github.com/tayoonabule/jcode/blob/9aad73a2ce973c0c9e3be575b6e77cad317b5055/crates/jcode-voice/src/streaming_capture.rs), [`crates/jcode-voice/src/resample.rs`](https://github.com/tayoonabule/jcode/blob/9aad73a2ce973c0c9e3be575b6e77cad317b5055/crates/jcode-voice/src/resample.rs), [`crates/jcode-voice/src/nari.rs`](https://github.com/tayoonabule/jcode/blob/9aad73a2ce973c0c9e3be575b6e77cad317b5055/crates/jcode-voice/src/nari.rs), and [`crates/jcode-voice/src/command_capture.rs`](https://github.com/tayoonabule/jcode/blob/9aad73a2ce973c0c9e3be575b6e77cad317b5055/crates/jcode-voice/src/command_capture.rs). Use these reachable modules as follow-up seams, and verify their behavior before adopting the local-checkout-specific safety claims above. The pinned root [LICENSE](https://github.com/tayoonabule/jcode/blob/9aad73a2ce973c0c9e3be575b6e77cad317b5055/LICENSE) is MIT.

## Verification log, 2026-10-22 UTC

Every primary URL above returned HTTP 200 on 2026-10-22, except the jcode path `crates/jcode-base/src/voice.rs`, which returned 404 at the pinned commit. The reachable `crates/jcode-voice/` modules listed above are the source for follow-up work.

Crate metadata from crates.io, newest version, not yanked:

| Crate | Version | Licence | Declared MSRV | Note |
|---|---|---|---|---|
| whisper-rs | 0.16.0 | Unlicense | not declared | Codeberg repo active. GitHub copy is archived, so cite Codeberg. |
| candle-core | 0.11.0 | MIT OR Apache-2.0 | not declared | Feature flags include `metal`, `cuda`, `accelerate` and `mkl`. |
| cpal | 0.18.2 | Apache-2.0 | 1.85 | README lists CoreAudio for macOS, iOS, tvOS and visionOS. |
| sherpa-onnx | 1.13.8 | Apache-2.0 | not declared | Official Rust bindings for sherpa-onnx. |
| sherpa-rs | 0.6.8 | MIT | not declared | Its crate README says "This crate is deprecated" and points to the official bindings. Do not adopt it. |

Commit dates: candle `12bb5d1` 2026-10-14, sherpa-onnx `a63f821` 2026-10-21, cpal `68f6f75` 2026-10-20, jcode `9aad73a` 2026-10-20.

Not measured: cold start, warm latency, memory, energy, word error rate, cancellation latency. No engine was built or run.

## Engine shortlist (proposal, for lead decision)

1. **sherpa-onnx official Rust API** (Apache-2.0). Streaming microphone ASR, Whisper, Zipformer, Parakeet and SenseVoice examples in one place. Native runtime, so not pure Rust. Its streaming microphone example fits push-to-talk most directly.
2. **Candle Whisper** (Apache-2.0). Pure Rust inference. Example only, with no shipped macOS latency data. Fits if the strict Rust constraint is held.
3. **whisper-rs** (Unlicense). Bindings to whisper.cpp with an optional Metal feature. Native C++ under Rust bindings. Fallback if 1 and 2 lose on the target machine.

Excluded: sherpa-rs (deprecated), and the jcode `voice.rs` path (absent at the pinned commit).

Next step, proposed: build each shortlisted engine behind the `Transcriber` trait on one Apple Silicon machine, using a fixed clip set, and record cold start, warm latency, memory, WER and cancellation. Gate on lead approval and load under 25, with the Cargo lock taken by `mkdir`.

## Recommendation

**Inference from Candle's Rust model, sherpa's breadth and CPAL's capture separation:** define a `Transcriber` trait over bounded PCM chunks with capability discovery, cancellation and typed errors. Keep capture, resampling, VAD/chunking, inference/provider adapter and transcript insertion as separate Rust-owned stages. Prefer push-to-talk and explicit submit: capture should never start from capability checks, app startup or seat activity. Maintain a text-input fallback and make offline model install optional.

Evaluate Candle and sherpa-onnx first in slice 02/08 for offline inference and real target-machine performance. Retain whisper.cpp as an alternate if latency/resource tests favor it. Do not choose based on repository examples alone. A hybrid fallback can be configured, but explain whether audio leaves the machine before upload. Never silently route recorded audio to cloud. Scrub PCM, temporary files and logs after transcription unless user explicitly saves audio. Include a visible recording indicator, cancel, review/edit transcript before submission, and microphone permission denied/no-device/model-missing/timeout states. Persist text only under normal conversation policy. Raw audio gets short-lived bounded handling.

Model code licence does not cover weights. Audit each downloaded model's licence, redistribution terms, size, checksum and provenance independently before offering it. Don't auto-download a multi-gigabyte model without consent. Measure cold start, warm latency, memory/energy, word error by representative language/noise samples and cancellation responsiveness on supported Apple Silicon. These have not been measured in this research.

## UI evidence

[Once voice message capture](https://mobbin.com/screens/ea56961f-6e2c-4262-a5a2-572e403418e2), Mobbin iOS reference searched and high-resolution image inspected 2026-10-21: one prominent record control, timeline/playback affordance, elapsed/maximum-length context, close/cancel and explicitly identified recipient. It is an outgoing voice-message flow rather than desktop dictation. Borrow visible capture state, duration, cancellation and destination clarity; add transcript review because Hull inserts text rather than sending a recording. Do not send voice anywhere from this screen. Mobbin does not grant code or image rights.

## Proof targets and decisions

Test mic permission denied, route/device switch, 44.1/48kHz stereo resampling, empty/clipped/oversize audio, cancellation mid-capture and inference, partial streaming result and provider outage. Verify no automatic submission. Verify no stale temporary audio after process restart. Check model license separately from engine crate. Profile real macOS devices before picking backend. No WER/latency comparison, security audit or package version pin was performed here.

## Refresh, 2026-10-23 UTC (macOS 27.2, M5)

Scope is unchanged: push-to-talk input, not voice output. This section extends the Oct 21 evidence above and does not replace it. Claims marked **Not verified** were not confirmed from a primary source in this pass. Nothing was built, downloaded or authenticated.

### Summary

- Search summaries describe Apple's SpeechAnalyzer and SpeechTranscriber as the macOS 26 and iOS 26 speech engine. The primary Apple page fetched in this pass returned only its title, so the API details are not verified from Apple's page.
- NVIDIA Parakeet TDT 0.6B v3 is a multilingual model with a CC BY 4.0 licence on its Hugging Face card. The sherpa-onnx pretrained-models page fetched here did not show a Parakeet entry, so its availability through sherpa-onnx is not verified.
- Cloud realtime services are hosted and billed, and they receive the audio. They belong behind an explicit opt-in.
- Nari's `qwen3-asr-fast` is a hosted WebSocket service with published prices. It is not a repository Hull can vendor.

### Engine evidence

| Option | Verified evidence (date, source) | Licence and cost | Not verified |
|---|---|---|---|
| Apple SpeechAnalyzer and SpeechTranscriber | Apple's developer pages exist for both, per [SpeechTranscriber](https://developer.apple.com/documentation/speech/speechtranscriber) (title only in this fetch) and [SpeechAnalyzer](https://developer.apple.com/documentation/speech/speechanalyzer) (search summary). | Part of macOS. No model download. Framework terms apply. | The 2.12 percent WER on LibriSpeech test-clean from the get-inscribe benchmark (July 2026). That page failed to fetch. Behaviour on macOS 27.2 and M5 is not measured. |
| NVIDIA Parakeet TDT 0.6B v3 | [Model card](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3), fetched 2026-10-23: 600 million parameters, 25 European languages, punctuation and timestamps, CC BY 4.0, Hugging Face release 2025-08-14. The card lists a GGUF q8_0 build for NeMo-Speech.cpp. | CC BY 4.0 on the weights, which needs attribution. Engine licences are separate. | The sherpa-onnx route for v3, and the "about 80 ms on Apple Silicon" figure from the request. |
| sherpa-onnx official Rust API | Carried forward from the Oct 21 table: Apache-2.0 bindings, streaming microphone examples, and `sherpa-rs` marked deprecated. | Apache-2.0. Native runtime, so not pure Rust. | Whether Parakeet v3 is a supported model in these bindings. Check before adopting. |
| ElevenLabs Scribe v2 Realtime | [ElevenLabs STT docs](https://elevenlabs.io/docs/capabilities/speech-to-text), fetched 2026-10-23: Scribe v2 Realtime, 90+ languages, word timestamps, and a vendor-stated latency of about 150 ms. | Hosted and paid. Audio goes to the vendor. | The 150 ms figure is the vendor's own. No independent measurement. |
| Deepgram Flux | [Flux quickstart](https://developers.deepgram.com/docs/flux/quickstart), fetched 2026-10-23: `/v2/listen`, `flux-general-en` and `flux-general-multi`, 80 ms chunks recommended, end-of-turn detection. | Hosted and paid. Audio goes to the vendor. | Pricing. Fit for dictation is an inference, because the docs describe turn-taking for voice agents. |
| AssemblyAI streaming | [Streaming quickstart](https://www.assemblyai.com/docs/speech-to-text/streaming), fetched 2026-10-23: billed on total time the WebSocket stays open, and sessions must be terminated. The example names `universal-3-6-pro`. | Hosted and paid. An idle open socket still costs money. | The "Universal-3 Pro" name in the request. The docs name `universal-3-6-pro`, so the current model name is not confirmed. |
| Nari `qwen3-asr-fast` | [Nari STT quickstart](https://docs.narilabs.com/stt-quickstart), fetched 2026-10-23: WebSocket at `wss://api.narilabs.com/v1/realtime?intent=transcription`, 16 kHz mono PCM16, `transcript.completed` event. [Models and pricing](https://docs.narilabs.com/models-and-pricing), fetched 2026-10-23: $0.12 per audio hour for `qwen3-asr-fast`, $0.06 for `qwen3-asr`. | Hosted, prepaid credits, server-side key. Not vendorable. | The "40 ms time to final segment" claim. It came from a search summary, not the product page. |
| Qwen3-ASR open weights (context) | [QwenLM/Qwen3-ASR](https://github.com/QwenLM/Qwen3-ASR), fetched 2026-10-23: Apache-2.0 code, 1.7B and 0.6B models, streaming and offline inference. | Code Apache-2.0. Weight licence not confirmed here. | Local latency on M5. |

### Nari source and licence check

- The Nari client is `crates/jcode-voice/src/nari.rs` in the jcode repository, at the pinned commit `9aad73a2ce973c0c9e3be575b6e77cad317b5055`. It is 893 lines, with the endpoint, a 6400-sample chunk size and a per-hour price.
- The jcode root licence at that commit is MIT, copyright 2025 Jeremy Huang. Reading it is allowed. Any reuse needs a PROVENANCE entry first.
- The module depends on `tokio-tungstenite`, `futures`, `serde_json`, `base64` and the crate's own `VoiceError`. A port would need those, not the repository.
- No open-source Nari runtime was found. Treat Nari as a hosted vendor adapter. Do not call it without opt-in, a stated data path, and a key kept outside the repository.

### Refreshed V0 reason (for the architect)

1. Local inference stays the default, behind a replaceable trait.
2. Apple SpeechAnalyzer is the cheapest first test on the target machine, since it needs no download. Its accuracy is unverified and must be measured.
3. Parakeet TDT 0.6B v3 stays a candidate local model. Confirm its sherpa-onnx route before adopting.
4. Cloud realtime is an opt-in adapter for Nari, ElevenLabs, Deepgram or AssemblyAI. Each needs a consent path, a visible indicator and a bounded cost.

### Not measured

Cold start, warm latency, memory, energy, word error rate and cancellation latency on macOS 27.2 with an M5. No engine was built or run.
