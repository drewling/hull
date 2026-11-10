# hull-voice

Local Parakeet speech-to-text adapter used by Runtime, plus macOS microphone capture.

- Entry: [src/lib.rs](src/lib.rs); capture in [capture.rs](src/capture.rs).
- Allowed deps: `hull-core`.
- Model files are supplied by the caller; this crate never downloads them.
- Trap: keep model loading and recognition off the GPUI render path.
