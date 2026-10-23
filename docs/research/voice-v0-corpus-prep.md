# Voice V0 corpus prep (research inputs)

Status: research inputs only. This file fills part of V0 item 3 in `docs/qa/voice-benchmark.md` (corpus and normalization). It does not freeze a corpus, pick a dataset, set a target, or download any audio.

Checked 2026-10-23 UTC from public pages. Cites `docs/qa/voice-benchmark.md` and `docs/research/voice-benchmark-inputs.md` on main.

## 1. Rules this prep follows

- No Tayo voice. No recording of the owner goes into the corpus.
- Open corpora and synthetic TTS only, for now.
- Common Voice is skipped until its terms are confirmed.
- No audio or weight download without a QA assignment and lead approval.

## 2. OpenSLR is not one licence

OpenSLR hosts many datasets, and each one carries its own licence. Do not assume one licence for the whole host. Pin the licence per dataset, from the dataset's own page, before any use.

Findings so far:

- The Hugging Face mirror of the OpenSLR collection says its datasets are distributed under CC BY-SA 4.0, and points to the Google language-resources licence page for detail. That is the mirror's statement, not the host's per-dataset terms.
- The Google language-resources repository says that unless otherwise noted its original files are Apache-2.0, and some datasets are CC BY 4.0. Each dataset's own notice decides its licence.
- MediaSpeech (SLR108) states CC BY 4.0 on its OpenSLR page. Its speech comes from media videos, so it is a candidate only for noisy or media-domain strata.
- LibriSpeech (SLR12) states CC BY 4.0 on its OpenSLR page, which was read directly on 2026-10-23. A Kaggle mirror says CC BY-SA 4.0. The OpenSLR page governs, and the mirror's statement is recorded as a conflict and not used.

Action for the corpus manifest: read the licence line on each candidate's OpenSLR page and record the exact SLR number, licence text and access date. Where two sources disagree, use the OpenSLR page and record the conflict.

## 3. Candidate sources for the strata

| Stratum | Candidate | Licence status | Note |
|---|---|---|---|
| Clean read English | LibriSpeech (SLR12) | CC BY 4.0 on OpenSLR page, read 2026-10-23 | Mirror conflict recorded (Kaggle says CC BY-SA 4.0). Confirm before any redistribution |
| Media and noisy speech | MediaSpeech (SLR108) | CC BY 4.0 on OpenSLR page | Covers French, Arabic, Turkish and Spanish only, so it adds no English stratum |
| Synthetic TTS | Owner-approved TTS voices | Per voice and per provider terms, unconfirmed | Mechanics only, not a quality corpus |

Synthetic speech from the committed fixture (`docs/qa/fixtures/voice-v0/`) stays mechanics-only, as that README already says.

## 4. Gaps this prep does not fill

- The corpus itself: no sample is selected, and no hash, duration or speaker count is recorded here.
- Reference transcripts for each sample, and the normalization rules for punctuation, casing and numerals (V0 item 3 still needs an owner decision).
- Accent, noise and domain labels for each sample. These need a rubric before scoring.
- Anything from Common Voice, which stays out until its terms are confirmed.
- Any licence check for model weights. That is separate, and `docs/research/voice-benchmark-inputs.md` already covers it.

## 5. What this does not establish

- Any WER, latency, memory or energy result for any engine.
- That any listed dataset is licensed for the Hull benchmark use. Each still needs its own confirmation.
- That any candidate is selected or ready.
