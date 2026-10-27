# Progress: Voice

State 2026-10-24: in progress. Design: [docs/architecture/voice.md](../../../../docs/architecture/voice.md).

## Current state

Slice 08 waits on transcription-to-draft and the signed-bundle microphone check.

## Built

- Core voice contract and `Transcriber` seam.
- `crates/voice`: local sherpa-onnx Parakeet adapter. Its build script downloads an archive without a hash; pin the hash.
- Model/runtime options, published artifact digests, licenses, and unverified Apple Silicon latency are recorded in [RESEARCH.md](RESEARCH.md) (2026-10-24).
- The New Work composer offers a deterministic sample-audio preview through the `Transcriber` seam, with an editable draft and discard action. This preview is explicitly not speech recognition and requires no microphone permission or external service.
- macOS CPAL capture is explicit-start only, requires a caller-selected maximum buffered duration, resamples bounded mono PCM to 16 kHz, and tears down its stream on cancellation, the selected duration limit, device error, stop or session drop. Fake-PCM lifecycle tests exercise capture beyond 30 seconds, selected-limit completion, invalid/unallocatable limits, device errors and cancellation. App-level transcription and real-device permission proof are still outstanding.

## Acceptance gaps

- The composer sample preview is deterministic and does not recognize speech. Real model-backed transcription and the release-app draft flow remain unproven.
- Fixed-corpus latency and accuracy measurements and a recorded demo have not been produced.
- Signed-app microphone capture and its reviewable transcript draft, checksum-verified model installation and offline use, and push-to-talk/dictation across every input including Inbox remain unproven.
- The Parakeet build archive is not hash-pinned.

## Next, in order

1. Wire explicit CPAL microphone capture, resampling, cancel and cleanup to the same reviewable draft. Before real-device proof, validate the signed app's `NSMicrophoneUsageDescription` and audio-input entitlement/signing metadata. See [ADR 0006](../../../../docs/adr/0006-native-dependencies-and-voice.md).
2. Install the local model with checksum verification and offline use, without hidden upload.
3. Push-to-talk and dictation into every input, including the inbox.
4. Fixed-corpus latency and accuracy, recorded demo.
