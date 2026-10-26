# hull-voice

Local speech-engine adapter behind the [core Transcriber seam](../core/src/voice.rs). Start at [src/lib.rs](src/lib.rs), with macOS microphone capture in [capture.rs](src/capture.rs).

The adapter consumes caller-supplied Parakeet model files, it does not download them. Keep model loading and recognition outside GPUI rendering. Capture produces mono audio for transcription, not a second agent or execution loop.

The presence of this crate does not establish app integration or slice acceptance. [The voice architecture](../../docs/architecture/voice.md) owns that feature contract and its remaining platform, cancellation and UI requirements.
