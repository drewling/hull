# hull-voice

Local Parakeet speech-to-text and the explicit, SHA-pinned model install.

- Entry: [src/lib.rs](src/lib.rs); install in [install.rs](src/install.rs), engine in [transcribe.rs](src/transcribe.rs).
- Allowed deps: `hull-core`. The `transcribe` feature pulls sherpa-onnx; the CLI builds without it.
- The app owns the microphone and calls `transcribe` with samples; this crate never captures audio.
- Trap: `transcribe` and `load` block, so they run on `spawn_blocking`; never call them on the GPUI thread.
