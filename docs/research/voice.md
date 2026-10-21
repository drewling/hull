# Voice

Checked 2026-10-21 UTC for GOAL.md requirement 12. Scope here is push-to-talk speech input/transcription, not voice output. FFI/native inference is permitted by lead's 2026-10-21 interim call: own orchestration stays Rust; put engines behind a replaceable Rust trait and retain a fallback. This is research, not that final ADR.

## Current OSS examples

| Example | Verified evidence, date and licence | Trade-off |
|---|---|---|
| [Candle Whisper](https://github.com/huggingface/candle/tree/12bb5d1f6350f4ea9827d9086f213feec1f0af6a/candle-examples/examples/whisper), Apache-2.0 | [README](https://github.com/huggingface/candle/blob/12bb5d1f6350f4ea9827d9086f213feec1f0af6a/candle-examples/examples/whisper/README.md), repo commit 2026-10-14, fetched 2026-10-21. Rust implementation, multilingual/offline Whisper example. | Strong candidate when strict Rust implementation matters. README proves an example, not shipped macOS latency, streaming microphone UX or model-license portability. Hardware backends/dependencies still need audit. |
| [whisper-rs](https://codeberg.org/tazz4843/whisper-rs), Unlicense | Current canonical project README fetched from Codeberg 2026-10-21; [API docs](https://docs.rs/whisper-rs/). Maintainer moved it from GitHub and continues there. | Established Rust bindings to whisper.cpp; optional Metal feature. Native C++ inference under Rust bindings, so not a pure-Rust engine. Github copy says migrated and should not be cited as active upstream. |
| [Official sherpa-onnx Rust API](https://github.com/k2-fsa/sherpa-onnx/tree/a63f82130d91d99a23a43f346104706881b31ff/rust-api-examples), Apache-2.0 | [Rust examples](https://github.com/k2-fsa/sherpa-onnx/blob/a63f82130d91d99a23a43f346104706881b31ff/rust-api-examples/README.md), commit 2026-10-21, fetched same day. Examples include streaming microphone ASR, Whisper, Zipformer and multilingual models. | Rich streaming/offline ASR coverage and microphone examples. Inference uses sherpa-onnx native runtime, not pure Rust. Prior `sherpa-rs` crate explicitly marks itself deprecated and says use these official bindings; do not start on the deprecated wrapper. |
| [CPAL](https://github.com/RustAudio/cpal/tree/68f6f752b2941ab101e2d7d67fe3f1caa67d9eaf), Apache-2.0 | [README](https://github.com/RustAudio/cpal/blob/68f6f752b2941ab101e2d7d67fe3f1caa67d9eaf/README.md), commit 2026-10-20. | Low-level audio-device discovery and CoreAudio capture on macOS; no speech recognition. Pair with one engine behind the Hull audio/transcription seam. |

Local jcode `bbdca493d97f6473b71a248764d13bc9c9b803fb`, MIT: `crates/jcode-base/src/voice.rs:1-31` requires explicit recording action, bounds audio size/duration/timeout and redacts sensitive details; `voice/streaming_capture.rs:21-45,92-116` owns cancellable recording and drop-stop; `voice/resample.rs:5-75` supplies chunk-independent mono resampling; `voice/nari.rs` provides streaming API integration. Port testable boundaries and safety, not subscription-specific assumptions. Root `LICENSE` confirms MIT.

## Recommendation

**Inference from Candle's Rust model, sherpa's breadth and CPAL's capture separation:** define a `Transcriber` trait over bounded PCM chunks with capability discovery, cancellation and typed errors. Keep capture, resampling, VAD/chunking, inference/provider adapter and transcript insertion as separate Rust-owned stages. Prefer push-to-talk and explicit submit: capture should never start from capability checks, app startup or seat activity. Maintain a text-input fallback and make offline model install optional.

Evaluate Candle and sherpa-onnx first in slice 02/08 for offline inference and real target-machine performance; retain whisper.cpp as an alternate if latency/resource tests favor it. Do not choose based on repository examples alone. A hybrid fallback can be configured, but explain whether audio leaves the machine before upload. Never silently route recorded audio to cloud. Scrub PCM, temporary files and logs after transcription unless user explicitly saves audio. Include a visible recording indicator, cancel, review/edit transcript before submission, and microphone permission denied/no-device/model-missing/timeout states. Persist text only under normal conversation policy; raw audio gets short-lived bounded handling.

Model code licence does not cover weights. Audit each downloaded model's licence, redistribution terms, size, checksum and provenance independently before offering it. Don't auto-download a multi-gigabyte model without consent. Measure cold start, warm latency, memory/energy, word error by representative language/noise samples and cancellation responsiveness on supported Apple Silicon. These have not been measured in this research.

## UI evidence

[Once voice message capture](https://mobbin.com/screens/ea56961f-6e2c-4262-a5a2-572e403418e2), Mobbin iOS reference searched and high-resolution image inspected 2026-10-21: one prominent record control, timeline/playback affordance, elapsed/maximum-length context, close/cancel and explicitly identified recipient. It is an outgoing voice-message flow rather than desktop dictation. Borrow visible capture state, duration, cancellation and destination clarity; add transcript review because Hull inserts text rather than sending a recording. Do not send voice anywhere from this screen. Mobbin does not grant code or image rights.

## Proof targets and decisions

Test mic permission denied, route/device switch, 44.1/48kHz stereo resampling, empty/clipped/oversize audio, cancellation mid-capture and inference, partial streaming result and provider outage. Verify no automatic submission and no stale temporary audio after process restart. Check model license separately from engine crate. Profile real macOS devices before picking backend; no WER/latency comparison, security audit or package version pin was performed here.
