# Fixed-corpus voice benchmark

This benchmark measures the local Parakeet transcriber against a fixed, speaker-stratified set of 100 short utterances from LibriSpeech test-clean. Selection is deterministic: exclude references longer than 12 whitespace-delimited words, sort by speaker ID then utterance ID, and take one utterance per speaker in repeated passes until 100 are selected. The checked-in TSV pins utterance IDs, speaker IDs, reference text, and the SHA-256 of decoded 16 kHz mono PCM. The metadata comes from `openslr/librispeech_asr` at revision `71cacbfb7e2354c4226d01e70d77d5fca3d04ba1`.

Sources: [OpenSLR LibriSpeech](https://www.openslr.org/12/) and the pinned [dataset metadata revision](https://huggingface.co/datasets/openslr/librispeech_asr/tree/71cacbfb7e2354c4226d01e70d77d5fca3d04ba1).

The clip list and harness are small. Audio is not checked in. Review the dataset's current terms on OpenSLR before redistributing any prepared clips.

## Validate the fixed list without downloads

From the repository root:

```sh
python3 scripts/voice-benchmark.py dry-run
```

This validates the checked-in manifest and reports the pinned dataset revision, sample and speaker counts, and provisional targets. It does not access the network, audio, or a model.

## Prepare the selected audio

```sh
python3 scripts/voice-benchmark.py prepare --output-dir "$HOME/voice-benchmark/audio"
```

Preparation fetches pinned metadata, verifies each ID, speaker and reference, downloads only those 100 FLAC clips, converts them with `ffmpeg` to 16 kHz mono signed PCM16 WAV, and verifies each PCM hash. Requests use a 30-second timeout, an exact HTTPS host allowlist enforced on redirects, and a 32 MiB per-clip compressed-audio limit. Metadata responses are capped at 16 MiB and pagination at 100 pages / 10,000 rows. Conversion has a 60-second process timeout and a 120-second decoded PCM ceiling; existing prepared WAVs are size-checked before reading. These bounds do not change the pinned manifest or corpus. Preparation does not fetch a recognition model.

## Run against an installed local model

Install the Parakeet model separately and pass its directory containing `encoder.int8.onnx`, `decoder.int8.onnx`, `joiner.int8.onnx`, and `tokens.txt`:

```sh
scripts/cargo-gate cargo run --release -p hull-voice --example fixed_corpus_benchmark -- \
  --manifest crates/voice/benchmark/librispeech-test-clean-100.tsv \
  --audio-dir "$HOME/voice-benchmark/audio" \
  --model-dir "$HOME/Library/Application Support/Hull/models/parakeet" \
  --hardware-label "Apple Silicon, model and OS details" \
  --threads 2 \
  --output "$HOME/voice-benchmark/result.json"
```

The runner verifies every PCM hash again. It rejects WAV files larger than the 30-second input limit before reading them, warms the recognizer once, then measures each of the 100 clips exactly once. Warm final-text latency starts when the final 100 ms PCM chunk is submitted and ends when the final transcript returns. It includes the offline decode/finalization step but excludes capture, VAD endpointing, and insertion into an app draft. VAD is not used. Latency percentiles use nearest rank over those 100 per-clip samples; the separate warm-up is excluded. JSON includes per-clip hypotheses, raw and normalized pooled WER counts/rates, p50/p95 latency, hardware label, and a `provisional_targets_met` latency result.

Normalized WER lowercases text, removes ASCII and curly apostrophes without splitting the word (`don't` becomes `dont`), and treats other punctuation and whitespace as word boundaries. Raw WER is reported separately without that normalization.

The JSON records runtime checkout metadata (revision and dirty status), the manifest SHA-256, model-file SHA-256 values, and the pinned `sherpa-onnx` version. Runtime checkout metadata describes the repository state when the runner executes. It does not identify the source used to build a prebuilt binary, so pair a result with an independently recorded build/source revision when running a prebuilt executable. The TSV pins the selected utterances and decoded PCM, not performance thresholds. The proposed targets are warm final-text p50 <= 1.0 s, p95 <= 2.0 s, and normalized pooled WER <= 10%. They are provisional measurement targets, not established product guarantees. Do not report a target result until the model run is completed on named hardware.
