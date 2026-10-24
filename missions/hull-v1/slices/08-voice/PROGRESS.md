# Progress: Voice

State 2026-10-23: in progress. Design: [docs/architecture/voice.md](../../../../docs/architecture/voice.md).

## Built

- Core voice contract and `Transcriber` seam.
- `crates/voice`: local sherpa-onnx Parakeet adapter. Its build script downloads an archive without a hash; pin the hash.
- Model/runtime options, published artifact digests, licenses, and unverified Apple Silicon latency are recorded in [RESEARCH.md](RESEARCH.md) (2026-10-24).

## Acceptance gaps

- Fixed-corpus latency and accuracy measurements and a recorded demo have not been produced.
- Microphone capture, checksum-verified model installation and offline use, and push-to-talk/dictation across every input including Inbox remain unproven.
- The Parakeet build archive is not hash-pinned.
- Cross-slice Slice 04 release proof:
  - Proven: real Luna low OAuth run through `hull -p`; auth-type route-selection test passed.
  - Not proven: app streaming, takeover, typing guard, handback, and held replay. The release app cannot load the CLI-created project because its workspace root is null.

## Next, in order

1. Microphone capture, resampling, cancel and cleanup.
2. Model install with checksum, offline use, no hidden upload.
3. Push-to-talk and dictation into every input, including the inbox.
4. Fixed-corpus latency and accuracy, recorded demo.
