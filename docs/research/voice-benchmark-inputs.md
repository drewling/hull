# Voice benchmark inputs (design-researcher, for core-qa)

Status: research inputs only. Answers part of the V0 decisions in `docs/qa/voice-benchmark.md` (PR 195, branch `docs/voice-benchmark`, c034b79). It does not select an engine, freeze a corpus, or set any target. Those are owner and QA decisions in `DECISIONS.md`.

Checked 2026-10-22 UTC. Cites `docs/research/voice.md` on `slice-08/voice-shortlist` at 155ed74 (PR 200), where the verification log lives. It is not yet on main.

## 1. Candidate and source pins (V0 item 4)

| Candidate | Source pin | Engine licence | Declared MSRV | Notes |
|---|---|---|---|---|
| Candle Whisper | huggingface/candle `12bb5d1f6350f4ea9827d9086f213feec1f0af6a`, committed 2026-10-14 | candle-core 0.11.0, MIT OR Apache-2.0 | not declared | Example loads OpenAI Whisper checkpoints `tiny` through `large-v3`, plus Distil-Whisper. |
| sherpa-onnx official Rust API | k2-fsa/sherpa-onnx `a63f82130d91d99a23a43f346104706881b31ff1`, committed 2026-10-21. Crate sherpa-onnx 1.13.8. | Apache-2.0 | not declared | Native sherpa-onnx runtime, not pure Rust. Examples download model files automatically when needed. V0 must pin and disable that download. |
| whisper-rs (alternate) | Codeberg `tazz4843/whisper-rs`, crate 0.16.0 | Unlicense | not declared | The GitHub copy is archived, so cite Codeberg. Native whisper.cpp underneath. |

Excluded: sherpa-rs 0.6.8. Its crate README says it is deprecated and points to the official bindings.

## 2. Weight and model licences (V0 item 4, kept separate from engine licences)

- OpenAI Whisper: the upstream README says "Whisper's code and model weights are released under the MIT License", citing the repository LICENSE (MIT, 2022 OpenAI).
- Hugging Face `openai/whisper-base`: card metadata lists `apache-2.0`, not MIT.
- Hugging Face `openai/whisper-tiny.en`: card metadata lists `apache-2.0`, not gated.

These two sources disagree for the same model family. V0 must pin the exact checkpoint, record which licence it relies on, and get the owner's acceptance before any weight is used. Do not treat the engine's MIT or Apache licence as covering the weights.

sherpa-onnx model licences were not checked here. The Rust API README names models but does not state their licences. V0 must check each model it uses separately.

## 3. Fixed-audio and corpus inputs (V0 item 3)

Not checked, and out of research scope. I did not source, download or inspect any audio. Owners must supply the consented corpus manifest and the reference-transcript source. No corpus rights were established here.

## 4. Gaps I did not fill

- V0 item 1 (destination inventory) and item 2 (target hardware, supported formats): not researched. They need the app and the Mac under test.
- V0 item 5 (numeric targets) and item 6 (run protocol): owner and QA decisions. This file supplies no numbers.
- No engine built, no model downloaded, no microphone used, no Cargo run.

## 5. What this does not establish

- Latency, memory, binary size, WER or energy for any candidate. These are the benchmark's job.
- That any candidate is pure Rust inference. Candle is the only pure-Rust candidate, and only per its own example.
