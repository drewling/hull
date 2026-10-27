# Progress: Voice

State 2026-10-27: in progress. Design: [docs/architecture/voice.md](../../../../docs/architecture/voice.md).

## Current state

Slice 08 remains in progress. Runtime and New Work now have a bounded macOS capture-to-local-transcript draft path. The signed microphone, installed-model, and end-to-end recognition proofs remain outstanding.

## Built

- Core voice contract and `Transcriber` seam.
- `crates/voice`: local sherpa-onnx Parakeet adapter. Its build script downloads an archive without a hash; pin the hash.
- Model/runtime options, published artifact digests, licenses, and unverified Apple Silicon latency are recorded in [RESEARCH.md](RESEARCH.md) (2026-10-24).
- The New Work composer now offers explicit Record, Stop, and Cancel controls. Stop transcribes locally into an editable draft at the pinned selection; Cancel discards the session. Neither action submits work. Draft discard restores the pre-record text. Project, Auto/seat target, composer field incarnation, and draft revision are fenced against stale completion. A caller-owned cancellation token lets Cancel and invalidation stop pending startup; Runtime checks it after model preparation and immediately before capture starts. Run is disabled while capture or transcription is active.
- Runtime owns macOS CPAL capture and local Parakeet transcription with a 30-second cap and local-only disclosure. Missing model fails closed before opening the microphone. The app reports model and device/permission errors inline.
- The annotated New Work voice lifecycle direction is included at [docs/design/ia/new-work-voice-recording.svg](../../../../docs/design/ia/new-work-voice-recording.svg).
- On 2026-10-27, `cancellation_during_model_load_prevents_capture_start` passed, as did strict Runtime and App Clippy and the full Runtime and App test suites, all via `scripts/cargo-gate`.

## Acceptance gaps

- The real microphone-to-model path has not been exercised because the checksum-verified model installer is not yet built and the local model files are absent. Signed-app microphone capture and its reviewable transcript draft remain unproven; the signed microphone smoke is intentionally deferred until model installation is available.
- Fixed-corpus latency and accuracy measurements and a recorded demo have not been produced.
- Push-to-talk and dictation across every input including Inbox remain unproven.
- The Parakeet build archive is not hash-pinned.

## Next, in order

1. Install the local model with checksum verification and offline use, without hidden upload. Then verify the signed release app's microphone permission and the real New Work transcript draft flow.
2. Push-to-talk and dictation into every input, including the inbox.
3. Fixed-corpus latency and accuracy, recorded demo, and designer acceptance.
