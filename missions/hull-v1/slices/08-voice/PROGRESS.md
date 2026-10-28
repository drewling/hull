# Progress: Voice

State 2026-10-28: in progress. Design: [docs/architecture/voice.md](../../../../docs/architecture/voice.md).

## Current state

Slice 08 remains in progress. Runtime and New Work have a bounded macOS capture-to-local-transcript draft path. A checksum-pinned, explicit local model installer is now implemented, but no model download or signed microphone-to-model run has been performed. The signed microphone and end-to-end recognition proofs remain outstanding.

## Built

- Core voice contract and `Transcriber` seam.
- `crates/voice`: local sherpa-onnx Parakeet adapter. The separate `sherpa-onnx-sys` build dependency downloads native archives without a pinned hash; this remains an acceptance gap.
- Model/runtime options, published artifact digests, licenses, and unverified Apple Silicon latency are recorded in [RESEARCH.md](RESEARCH.md) (2026-10-24).
- Runtime has an explicit `hull voice install` command for the published Parakeet v3 int8 archive. It checks the pinned 487,170,055-byte size and SHA-256 before extraction, extracts only the four required model files from the expected archive root into a staging directory, writes the model attribution notice, and promotes the complete install. Ctrl-C cooperatively stops download or extraction and waits for temporary archive and staging cleanup. Existing complete installs are kept. Installer unit tests cover checksum rejection before extraction, allowlisted extraction, retaining an existing local model without a network request, and cancellation cleanup. The command has not been used to download the model.
- The New Work composer now offers explicit Record, Stop, and Cancel controls. Stop transcribes locally into an editable draft at the pinned selection; Cancel discards the session. Neither action submits work. Discard restores the pre-record text only while the inserted transcript is untouched; once the user edits it, the action becomes Keep edits and never replaces composer text. Project, Auto/seat target, composer field incarnation, and draft revision are fenced against stale completion. A shared atomic admission token arbitrates Cancel against the actual input-stream start: if Cancel wins, stream startup is never invoked; if startup admission wins, the composer remains in a canceling state until Runtime drops the capture and discards audio. Run stays disabled during capture, transcription, and pending cancellation.
- Runtime owns macOS CPAL capture and local Parakeet transcription with a 30-second cap and local-only disclosure. Missing model fails closed before opening the microphone. The app reports model and device/permission errors inline.
- The annotated New Work voice lifecycle direction is included at [docs/design/ia/new-work-voice-recording.svg](../../../../docs/design/ia/new-work-voice-recording.svg).
- On 2026-10-27, the initial model-load cancellation path passed `cancellation_during_model_load_prevents_capture_start`. The final merged head `54fbef24b21f0ad00f8a8234e7a4e107038bc4e7` passed `cargo fmt --check`, strict Clippy, and full tests for `hull-voice` (13 tests), `hull-runtime` (348 unit, 66 acceptance, 2 restart integration), and `hull-app` (286 tests) through `scripts/cargo-gate`. Focused tests cover cancellation during model loading and both atomic input-stream admission winners. Core3 independently reviewed the admission race and reconfirmed the prior merged head; the latest main merge did not change the reviewed voice files.
- The signed normal release candidate at this head passed strict codesign verification (SHA-256 `b9e03e7bf0bbdf5388a0328195846f4a2c2488690b5362d9c2e071ad99de9594`). A separate `offscreen-capture` build produced light and dark New Work composer and closed-state images with isolated data directories; the frontmost app remained unchanged. These static captures do not exercise native window presentation, microphone capture, transcription, or provider submission.

## Acceptance gaps

- The real microphone-to-model path has not been exercised. The installer is implemented but has not downloaded the model, and local model files are absent. Signed-app microphone capture and its reviewable transcript draft remain unproven. Do not treat the static offscreen composer captures as microphone, transcription, or provider evidence.
- Fixed-corpus latency and accuracy measurements and a recorded demo have not been produced.
- Push-to-talk and dictation across every input including Inbox remain unproven.
- The separate `sherpa-onnx-sys` native build archives are not hash-pinned.

## Next, in order

1. Run the explicit installer, verify the installed model files, then verify the signed release app's microphone permission and the real New Work transcript draft flow.
2. Push-to-talk and dictation into every input, including the inbox.
3. Pin and verify the `sherpa-onnx-sys` native build archives, then complete fixed-corpus latency and accuracy, recorded demo, and designer acceptance.
