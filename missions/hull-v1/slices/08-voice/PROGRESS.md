# Progress: Voice

State 2026-10-28: in progress. Design: [docs/architecture/voice.md](../../../../docs/architecture/voice.md).

## Current state

Slice 08 remains in progress. Runtime and New Work have a bounded macOS capture-to-local-transcript draft path. A checksum-pinned, explicit local model installer is implemented, and the pinned model files are present in isolated test data. The signed microphone run on 2026-10-28 produced spoken words in the editable composer draft, confirmed by Tayo through advisor-lead. Tayo also observed recording stop after switching windows. The monitor no longer cancels an explicitly started recording on window/app focus loss; it remains bounded to 30 seconds with explicit Stop and Cancel. A deterministic GPUI regression that deactivates the test window passed on 2026-10-28. Full `cargo clippy -p hull-app --all-targets -- -D warnings` and `cargo test -p hull-app` also passed (305 tests). A signed release build and code-signature verification passed. A live cross-window acceptance run remains unverified.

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
- On 2026-10-28, the first signed New Work microphone attempt used isolated model files and reached Record, then aborted in `start_voice_monitor`: the app log reported “there is no reactor running” at `voice.rs:197`, and the macOS crash report showed `tokio::time::Sleep::new_timeout` on the GPUI-spawned monitor and SIGABRT. Replacing the Tokio sleep with `BackgroundExecutor::timer` fixes the executor mismatch. The focused GPUI-context regression passed (1 test), strict App Clippy passed, all 304 App tests passed on pushed head `32c8b4fc84be0408ac2eb8e1faf941f24e138879`, and its release candidate passed strict code-signature verification (SHA-256 `eae85bb8464460851404244fbfa98401d84d5d3fa2a8877639dc3e355efd480d`). The regression exercises the monitor timer helper, not microphone capture or transcription.

## Acceptance gaps

- The signed timer-fix candidate completed a real microphone-to-model run: advisor-lead confirmed that Tayo's spoken words appeared in the editable composer draft and were not submitted. The focus-loss change passed its focused GPUI regression, full App Clippy, all 305 App tests, and signed release build/code-signature verification. A separate live cross-window check remains unverified: an attempted no-speech run did not establish that capture had started. Do not treat the earlier speech-to-draft result as proof of the changed focus behavior.
- Fixed-corpus latency and accuracy measurements and a recorded demo have not been produced.
- Push-to-talk and dictation across every input including Inbox remain unproven.
- The separate `sherpa-onnx-sys` native build archives are not hash-pinned.

## Next, in order

1. Run the explicit installer, verify the installed model files, then verify the signed release app's microphone permission and the real New Work transcript draft flow.
2. Push-to-talk and dictation into every input, including the inbox.
3. Pin and verify the `sherpa-onnx-sys` native build archives, then complete fixed-corpus latency and accuracy, recorded demo, and designer acceptance.
