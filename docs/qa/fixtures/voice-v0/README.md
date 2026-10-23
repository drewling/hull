# V0 fixed synthetic speech fixtures

Plan item: `08-voice/V0` (fixed-input mechanics only; no candidate selection or benchmark result).

## Provenance and boundary

This fixed, non-human speech set was generated on 2026-10-23 on macOS 27.2 (build 26B5091g, Apple M5) with the installed macOS `say` voice `Samantha` (`en_US`), at 175 words/minute. Each file is mono, 16 kHz, signed 16-bit little-endian PCM WAV. The checked-in WAV bytes and SHA-256 values below are the immutable fixture inputs. No microphone, human voice, network service, model, or recognizer was used. The 2026-10-23 mainline corpus decision records a small fixed subset of public CC BY 4.0 OpenSLR LibriSpeech `test-clean` and `test-other` plus TTS, with audio kept in the local proof directory rather than Git. This branch contributes only the TTS fixtures; it does not include or claim verification of those public-corpus samples. Common Voice remains out until its terms are confirmed.

The fixtures exercise only short/medium/long fixed-audio input plumbing. They do not supply noisy, multilingual, accent-diverse or domain-balanced coverage, reference-quality evidence, or a public/licensed corpus. Numeric acceptance targets are not set here. No engine was run, so no transcription, WER, cold/warm latency, resource, or cancellation result is claimed.

## Pinned samples

| ID | File | Fixed transcript | Duration | SHA-256 |
|---|---|---|---:|---|
| `v0-short` | `v0-short.wav` | “Move the draft to review.” | 1.490375 s | `a30797ccf22c32309c86457fd4ff300760254831e42c1b70267dac6a91a29115` |
| `v0-medium` | `v0-medium.wav` | “Please save the meeting notes in the project folder and leave the original document unchanged.” | 4.897500 s | `ccc0afed11ac0410b2e2780a56c40ba168fccfe3dba14f14e28d419f7e7157f4` |
| `v0-long` | `v0-long.wav` | “For the next release, summarize the customer feedback, separate confirmed defects from feature requests, preserve the quoted error message exactly, and prepare an editable draft for review without sending it.” | 12.203563 s | `40652b55486077f9584ef83f1546875fd20d68ca13dee3cb5bb363d8c4e35697` |

## Reproducibility and later measurement

The files were generated directly as WAV (no intermediate or lossy conversion):

```sh
say -v Samantha -r 175 -o v0-short.wav --file-format=WAVE --data-format=LEI16@16000 --channels=1 'Move the draft to review.'
```

The other two transcripts are preserved verbatim in the manifest table. Regeneration may vary with OS/TTS updates; use the committed audio and verify hashes instead of silently replacing it. Future V0 candidate runs should feed each exact WAV to every comparable candidate and record cold initialization separately from warm decode start-to-final time, all with monotonic clocks and the approved repetition/summary protocol. The current V0 plan has no selected engine, target hardware matrix or numeric thresholds, so this set is a pinned input only and cannot produce an acceptance verdict by itself.

## Requirement-to-check status

| V0 requirement | This artifact | Status |
|---|---|---|
| Fixed, reproducible input | Three committed WAVs, exact transcript, format, duration and hash | Fixture input pinned; not a complete representative corpus. |
| Short/long latency coverage | Short, medium and long duration classes | Ready to feed a later candidate benchmark; latency not measured. |
| WER and linguistic strata | Transcript text supplied | No recognizer or WER calculation; only en-US TTS, no noise/accent strata. |
| Candidate/build/license provenance | Source tool/voice and host recorded | No engine/weights selected or downloaded; TTS asset rights for broader redistribution still require review. |
| Capture/cancellation/resource/privacy | No capture or inference occurred | Hardware, app, cancellation, resource and privacy integration checks remain open. |
