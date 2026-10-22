# Slice 08 V0 input validation and proposal

Status: proposal for core-qa and the owners. It selects no engine, downloads no model or audio, runs no live or provider test, and claims no benchmark result. Checked 2026-10-22 against `docs/qa/voice-benchmark.md` on main at `37bdcb4`, ADR 0006, and the voice research inputs on main in `docs/research/voice-benchmark-inputs.md` and `docs/research/voice.md` (merged from PR 200, commit `db85517`).

Plan item: `08-voice/V0`.

## 1. Summary

- Package metadata and licences check out for the three candidates, with one gap: none of the three Rust sources declares an MSRV at the pinned commit. cpal does declare 1.85 on crates.io.
- The Whisper weight licence is contradictory across sources. The upstream repository says MIT, and two Hugging Face cards say Apache-2.0. The owner must choose which checkpoint and licence to rely on before any weight is used.
- The sherpa-onnx examples are not a pure-Rust path. The mic example pulls cpal 0.16, not the 0.18.2 that PR 200 cites.
- No consented corpus exists in the repository. The public reference stratum I can cite is LibriSpeech, which is read audiobook speech and does not match Hull's dictation domain. Hull needs its own consented recordings.
- Cargo was not run. Host load was 83 at 12:27 local time, above the limit of 25, and `/tmp/hull-cargo.lock` is held by another seat with no owner file. Cargo stays closed until that changes and the lead approves.

## 2. Candidate source pins and package metadata

| Candidate | Pin | Engine licence | Declared MSRV | Build and packaging facts | Evidence |
|---|---|---|---|---|---|
| Candle Whisper | `huggingface/candle` `12bb5d1f6350f4ea9827d9086f213feec1f0af6a`, committed 2026-10-14 | `candle-core` 0.11.0 is `MIT OR Apache-2.0` | None. The workspace `Cargo.toml` at the pin has no `rust-version`, and crates.io gives `rust_version` null for 0.11.0 | The workspace `exclude` list removes `candle-kernels`, `candle-metal-kernels` and `candle-onnx`. Feature flags include `metal`, `cuda`, `accelerate` and `mkl` | [Workspace Cargo.toml at pin](https://raw.githubusercontent.com/huggingface/candle/12bb5d1f6350f4ea9827d9086f213feec1f0af6a/Cargo.toml), [crates.io candle-core](https://crates.io/api/v1/crates/candle-core) |
| sherpa-onnx official Rust API | `k2-fsa/sherpa-onnx` `a63f82130d91d99a23a43f346104706881b31ff1`, committed 2026-10-21 | `sherpa-onnx` 1.13.8 is Apache-2.0 | None declared. crates.io gives `rust_version` null for 1.13.8 | The `sherpa-onnx` crate defaults to the `static` feature. The examples depend on `cpal = "0.16"` behind a `mic` feature. Native sherpa-onnx runtime underneath | [Examples Cargo.toml at pin](https://raw.githubusercontent.com/k2-fsa/sherpa-onnx/a63f82130d91d99a23a43f346104706881b31ff1/rust-api-examples/Cargo.toml), [crates.io sherpa-onnx](https://crates.io/api/v1/crates/sherpa-onnx) |
| whisper-rs (alternate) | Codeberg `tazz4843/whisper-rs`, crate 0.16.0 | Unlicense | None declared. crates.io gives `rust_version` null for 0.16.0 | Native whisper.cpp underneath. Optional `metal`, `coreml` and `openblas` features | [crates.io whisper-rs](https://crates.io/api/v1/crates/whisper-rs) |
| cpal (capture seam, not an engine) | crate 0.18.2 | Apache-2.0 | 1.85 | README lists CoreAudio for macOS | [crates.io cpal](https://crates.io/api/v1/crates/cpal) |

Notes for core-qa:

- Pins: all three SHAs are 40 characters in the research files, and each one resolves through the GitHub API according to PR 200's log. I did not re-resolve them in this pass.
- Version mismatch: the PR 200 inputs cite cpal 0.18.2 for capture. The official sherpa-onnx examples use cpal 0.16. Whichever capture crate Hull adopts, the V0 record should name it and its MSRV, and not inherit the example's version.
- Pure-Rust claim: only Candle is a Rust inference implementation. sherpa-onnx and whisper-rs are bindings to native runtimes, so neither can be described as pure Rust inference.

## 3. Model and weight licences

Engine code licence does not cover model weights. Each checkpoint needs its own record.

| Source | What it says | Evidence |
|---|---|---|
| OpenAI Whisper repository | MIT License, copyright 2022 OpenAI | [LICENSE at main](https://raw.githubusercontent.com/openai/whisper/main/LICENSE) |
| `openai/whisper-base` model card | `License: apache-2.0`, the same card lists 99 languages | [Hugging Face card, fetched 2026-10-22](https://huggingface.co/openai/whisper-base) |
| `openai/whisper-tiny.en` model card | `License: apache-2.0`, English-only | [Hugging Face card, fetched 2026-10-22](https://huggingface.co/openai/whisper-tiny.en) |
| sherpa-onnx model files | Not checked. The Rust examples name models but do not state their licences | PR 200 inputs, section 2 |

Decision blocker B1: the owner must pick the licence each Whisper checkpoint is used under. Until then, V0 uses no Whisper weight. Recording the upstream MIT statement and the Apache-2.0 card metadata side by side does not resolve the conflict. Hugging Face metadata may lag or differ from the original release, so the owner should decide from the checkpoint's own terms.

Each sherpa-onnx model used in V0 needs a separate licence check on its own model card before download is authorized.

## 4. Build, MSRV and packaging questions for the bounded check

These are the only checks that would need Cargo. They are not run.

1. `cargo metadata` for each candidate at its pin, to confirm declared rust-version and feature graph without building native code.
2. `cargo check` of a throwaway crate that depends on one candidate at a time, with `JOBS=4` and sccache, after the lead approves and the mutex is held. Native builds (whisper.cpp, sherpa-onnx static libraries) are heavy, so each one is a separate Cargo job.
3. Build-time network fetch (verified by reading source, not by building). The `sherpa-onnx-sys` build script at the pinned SHA (`sherpa-onnx/rust/sherpa-onnx-sys/build.rs`, 887 lines) downloads prebuilt native libraries from `https://github.com/k2-fsa/sherpa-onnx/releases/download` unless `SHERPA_ONNX_LIB_DIR` points to an existing directory. `SHERPA_ONNX_ARCHIVE_DIR` can supply a local archive instead, and the script fails if that archive is missing. `DOCS_RS` skips the step. V0 must set one of the two local variables for every offline build, and the run record must state which one was used. Model files are separate: the Rust examples download them when needed, per the PR 200 inputs, and V0 must pin and disable that download.

Open question for core-qa: is a native-build check in scope for V0, or only metadata? Native builds are the expensive part under host load 83.

## 5. Target hardware and formats (assumptions for the owner to confirm)

Assumptions, not decisions:

- Hardware: Apple Silicon Mac. The model and Mac must be named in the V0 record. Memory and chip variant change every resource number.
- OS: the macOS build the release app targets. Not yet recorded in the repository.
- Capture device: built-in microphone plus one external USB or Bluetooth microphone, so that route switching is tested.
- Capture format: the device's native format, likely 44.1 or 48 kHz, stereo or mono. PR 200 lists 44.1 and 48 kHz stereo resampling as a test case.
- Model input: the Hugging Face `whisper-base` card's French example casts audio to `Audio(sampling_rate=16_000)`. I did not verify the input rate used by the Candle example or by sherpa-onnx's Whisper example. Each candidate's required input rate must be recorded in the run record, and candidates receive the same clip set only where they accept the same format.
- Resampling: fixed once, in the preprocessing step, and recorded. Do not resample per candidate.

Decision blocker B2: owner names the Mac model, macOS build and microphone set. Without these, V0-5 resource numbers have no meaning.

## 6. Destination inventory (V0 item 1)

Not established by this research. The benchmark plan says the current `crates/app/src` inventory does not show a complete voice-input surface. Decision blocker B3: core-qa or the designer lists each editable Hull destination (Compose, inbox answer field, and any others) with its stable identity and revision contract. Without this, no insertion test can be designed.

## 7. Fixed-corpus proposal

### 7.1 Sources

- Primary, Hull's own: short dictated English phrases recorded by consenting owners and volunteers, with written consent for evaluation use. This is the only corpus that matches push-to-talk field dictation, including product and seat names. No recording exists yet.
- Public reference stratum: LibriSpeech test-clean and test-other. The [OpenSLR LibriSpeech page](https://www.openslr.org/12) lists the corpus under CC BY 4.0, and it lists the dev and test sets apart from the training sets. Use it as a fixed reference for comparing candidates on a known benchmark, not as the representative domain. It is read audiobook speech, so it will not show Hull's behavior on short dictated fields.
- Not used: Common Voice. The dataset page returned no content on fetch, so its licence and terms are unverified here.

Decision blocker B4: owner approves the consent wording for the in-house recordings and the evaluation use allowed under CC BY 4.0 for the LibriSpeech stratum.

### 7.2 Manifest fields

Follow the table in `docs/qa/voice-benchmark.md`. Add for each entry: source (in-house or LibriSpeech), consent or licence reference, speaker count, and the reason any sample is excluded. Exclusions must be recorded before scoring.

### 7.3 Strata

- Language: English only for V0. Non-English is a V0 gap and must be listed as a limitation if the owner does not add it.
- Condition: quiet room, background noise, and far-field from the Mac.
- Length: under 5 seconds, 5 to 20 seconds, and the V0 maximum utterance length (owner to set).
- Domain: general speech, plus a tagged subset with Hull vocabulary (product names, seat names, branch names, command names).
- Speakers: at least the number the owner agrees to, with speaker identity kept out of public artifacts.

### 7.4 Normalization

- Keep the raw hypothesis and the verbatim reference for every sample.
- Derive one normalized reference and one normalized hypothesis using the same rule set. Rules to freeze before scoring: case, punctuation, numerals (spelled or digits), contractions, and disfluencies (keep or drop, decided once).
- Compute WER per sample and per stratum from the normalized pair. Report the raw pair alongside it.
- Empty output, timeout, decode error and unsupported input count as failures, not zero-error samples.

## 8. Run protocol (proposal, numbers for the owner)

- Repetitions per sample per candidate: owner sets N. This proposal gives no number.
- Cold start: a fresh process per run, timed from process start to model ready. Warm: model loaded once, then timed per sample. Keep them in separate tables.
- Timing points: monotonic clock at capture start, first partial (if the candidate has partials), release, and final stable text. Missing partials are reported as unavailable.
- Resource: RSS and CPU time per phase (idle, capture, inference), with the measurement tool and version recorded.
- Order: randomize candidate order per repetition to reduce warm-up bias. Record the order.
- Outliers: kept in every table. No pruning after results are seen.
- Run record: follow the run record in `docs/qa/voice-benchmark.md`, with the candidate SHA, toolchain, machine, and corpus checksum.

Decision blocker B5: numeric targets for quality, latency, resources and cancellation go into `DECISIONS.md` before scoring. This proposal does not set any.

## 9. Decision blockers

| ID | Blocker | Owner | Needed before |
|---|---|---|---|
| B1 | Whisper checkpoint and weight licence choice (MIT upstream vs Apache-2.0 cards) | Owner | Any Whisper weight download |
| B2 | Named Mac model, macOS build, microphone set | Owner | Resource and latency runs |
| B3 | Destination inventory and insertion interfaces | core-qa or designer | Insertion tests |
| B4 | Consent wording and LibriSpeech evaluation use | Owner | Corpus freeze |
| B5 | Numeric targets and run protocol numbers in `DECISIONS.md` | Owner and core-qa | Scoring |
| B6 | Whether native builds are in V0 scope (Cargo cost under host load) | core-qa with lead | Any `cargo check` |
| B7 | sherpa-onnx model licences, checked per model | Owner | Any sherpa model download |

## 10. Not verified in this pass

- Runtime behavior of the sherpa-onnx build. Section 4 is based on reading `build.rs` at the pinned SHA. I did not build it, so the download path is confirmed in source only.
- Pin resolution through the GitHub API in this pass. PR 200 reports it, not re-run here.
- Common Voice terms.
- Any engine build, model download, audio download, microphone run or cloud call.
- Any latency, accuracy, memory or energy number.
