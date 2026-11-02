# Progress: Voice

State: in progress.

## Built

- Local dictation path captures speech into editable drafts in supported App inputs. Submission remains a separate user action; Stop and Cancel are explicit, and recording is bounded.
- Local Parakeet transcription, push-to-talk controls, missing-model discovery and install guidance are implemented. The installer stages the expected model files, validates them before promotion, preserves complete existing installs and cleans up on cancellation.
- Offline fixed-corpus accuracy and latency measurement is available. It is benchmark evidence only, not live microphone acceptance or comparison evidence.
- PR #1101 includes the disabled Dictate reason in its accessible name. The name is source-verified, not heard in VoiceOver.
- The `sherpa-onnx-sys` 2.0.0 automatic static macOS archive path now pins SHA-256 for ARM64 and x86_64, verifies downloaded/local/cached archive bytes, serializes cache access and stages extraction. Unsupported automatic targets fail closed; `SHERPA_ONNX_LIB_DIR` remains an explicit caller-trusted bypass. Local ARM64 `cargo build -p hull-app --offline` and x86_64-target build-script checks passed. Extracted files are trusted local build cache: the marker does not hash them individually, and Cargo may not rerun the build script when extracted files change. The upstream release is mutable and has no signed archive attestation, so the pins establish byte integrity, not publisher authentication. Architect review and integrated staging validation remain pending.

## Acceptance gaps

- Current integrated-head live microphone and push-to-talk proof remains open for New Work, seat composer and Inbox answer. Verify recording, transcription, editable insertion point, repeat dictation, focus/window changes and cancellation without losing existing draft text or submitting unexpectedly.
- Capture a window-only demo through the approved route and review current light/dark states, focus ring, Recording/Transcribing, Dictate tooltip, unavailable-model state and Inbox refresh interaction.
- Run the required same-corpus comparison and obtain designer review. Offline metrics do not prove live App behavior or a comparison.
- Validate the final integrated source through the existing staging policy. Current-head native microphone and visual proof are not claimed; this progress record adds no per-feature validation gate.

## Safety conditions

Dictation inserts editable text only. Never auto-run, send or answer. Cancel must discard pending speech without losing unrelated draft text. Missing model, denied permission and transcription failure must report the actual condition, preserve drafts and leave ordinary typing available. Do not change the owner's permissions for acceptance.

## Recent change

- Debug-only simulated voice fixture helpers are gated out of optimized release builds. The fix in 73a9f417 was included in the successful optimized release build of integrated source 08ee0b3. This is compile evidence only; live microphone, Send/Stop and visual proof remain open.

## Next

1. Complete the approved awake-session live input checks and window-only demo.
2. Run the comparison, review the visuals and validate the final integrated build.
3. Resolve the native archive integrity gap without weakening model-install safety.
