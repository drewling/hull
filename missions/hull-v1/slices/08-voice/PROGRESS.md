# Progress: Voice

State: in progress.

## Acceptance gaps

- Current integrated-head live microphone and push-to-talk proof remains open for New Work, seat composer and Inbox answer. Verify recording, transcription, editable insertion point, repeat dictation, focus/window changes and cancellation without losing existing draft text or submitting unexpectedly.
- Capture a window-only demo through the approved route and review current light/dark states, focus ring, Recording/Transcribing, Dictate tooltip, unavailable-model state and Inbox refresh interaction.
- Run the required same-corpus comparison and obtain designer review. Offline metrics do not prove live App behavior or a comparison.
- Validate the final integrated source through the existing staging policy. Current-head native microphone and visual proof are not claimed; this progress record adds no per-feature validation gate.

## Safety conditions

Dictation inserts editable text only. Never auto-run, send or answer. Cancel must discard pending speech without losing unrelated draft text. Missing model, denied permission and transcription failure must report the actual condition, preserve drafts and leave ordinary typing available. Do not change the owner's permissions for acceptance.

## Next

1. Complete the approved awake-session live input checks and window-only demo.
2. Run the comparison, review the visuals and validate the final integrated build.
3. BLOCKED on publisher checksum: the re-uploaded upstream k2-fsa/sherpa-onnx asset digest (1495e91b59d7fc53ddca91f3431758ec99f8fa253fdb0e1e851be0f72b14b0f9) differs from checksum.txt (5793d0fd397c5778d2cf2126994d58e9d56b1be7c04d13c7a15bb1b4eafb16bf). Encoder, decoder, joiner and test WAV hashes match Hugging Face revision ed5d745, but tokens.txt differs. Keep the pin unchanged until the publisher confirms the token file and archive checksum.

## Spec sections for UI proof (design-designer, 6 Nov 2026)

- Dictation states and copy: `docs/design/screens/hull.md` voice paragraph ("Transcribing…", "Canceling…", install copy). Recording in New Work: `docs/design/screens/new-work.md` (recording state is in open PR #1860).
