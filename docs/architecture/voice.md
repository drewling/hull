# Voice architecture

Voice is draft-only input, not a command or an answer. The current scope and acceptance are in [Slice 08](../../missions/hull-v1/slices/08-voice/SPEC.md) and its [progress](../../missions/hull-v1/slices/08-voice/PROGRESS.md). Implemented types and limits live in `crates/voice` and their Runtime and App consumers, not in a parallel Rust API specification here.

## Capture and insertion

- Capture begins only through an explicit user action. A readiness check must not start the microphone, request permission, or download a model. Model installation is explicit.
- Stop ends capture and starts transcription. Cancel stops capture and invalidates late results. A transcript remains editable draft text and never submits, answers, or dispatches work by itself.
- Pin the target and draft revision for each session. Insert only into the matching target without overwriting intervening edits; never insert a stale result into the newly focused field.
- Bound audio, buffering, and transcript output. Release capture resources on all terminal paths. Do not persist raw PCM or expose audio, transcripts, device details, or provider responses through diagnostic logs.
- A recording deliberately started by the user remains bounded on focus loss; losing a push-to-talk key gesture, device loss, and shutdown need explicit cancellation or failure handling. Preserve deterministic Stop/Cancel behavior.

## Backends and evidence

The selected direction is local-first, with Parakeet and an Apple SpeechAnalyzer backend, plus an opt-in cloud realtime path. A cloud route requires explicit audio disclosure and consent, never automatic fallback. Selection is not evidence that a backend is implemented, licensed or accepted. Verify model and engine licensing before distribution.

Signed microphone permission, real-device behavior, latency and accuracy are separate from fixture or mounted-test coverage. Use the Slice 08 proof contract for acceptance; report what a run actually demonstrated.

## macOS packaging

The packaged app needs `NSMicrophoneUsageDescription` in `scripts/macos/Info.plist` and the audio-input entitlement in `scripts/macos/Hull.entitlements`. Sign with `scripts/sign-dev app <path-to-Hull.app>` and verify the signed bundle and its embedded entitlement before distribution. Do not grant the entitlement to compiler-linked helper binaries.
