# Slice 08 voice design brief (V4)

Owner: design.designer. Date: 2026-10-22. Status: V0/V1 contract input, not accepted UI. Finish before V5. Plan item: `08-voice/V4`.

Authority:
- The [slice 08 plan](../../missions/hull-v1/slices/08-voice/PLAN.md) owns scope and behavior. [GOAL](../../GOAL.md) requirement 12 is product authority.
- The accepted [slice 04 workbench brief](slice-04-workbench.md) (U2a) is the visual authority. This brief adds no tokens, sizes or colors.
- New Lucide uses, each checked to exist at tag 1.61.0 on 2026-10-22 before V5 vendors them: `mic`, `mic-off`, `square` (stop).
- V0 freezes the input inventory, engine and limits. Names here are UI states, not APIs.

## 1. Design read

Voice is a faster way to type into a Hull field. It never sends, answers, approves or types into a terminal. The user should always know three things at a glance:

1. Is the microphone on right now?
2. Where will the words go?
3. How do I stop, throw it away, or undo it?

Everything else (accuracy, speed, engine choice) is V0 and V6's measured work. This brief does not claim a latency.

## 2. What the references do

| Product | Source, checked 2026-10-22 | What Hull takes | What Hull does not |
| --- | --- | --- | --- |
| Wispr Flow | [What is Flow](https://docs.wisprflow.ai/articles/2772472373-what-is-flow), [Outlook guide](https://docs.wisprflow.ai/articles/9272331366-use-flow-with-microsoft-outlook), [Secure Event Input](https://docs.wisprflow.ai/articles/8841649969-fix-flow-shortcuts-blocked-by-macos-secure-keyboard-entry-secure-event-input) | Hold a key, speak, release. The text lands where the cursor was. Escape cancels and is kept from the app underneath. Its docs tell the user to read the text before sending | System-wide insertion into other apps (out of scope in the plan). Inserting with no way to see the target first. Cloud transcription by default: its docs say transcription needs internet |
| Dots by OpenAI | [Meet dots](https://learn.chatgpt.com/docs/dots), [dots channels](https://learn.chatgpt.com/codex/dots/channels.md), [ChatGPT dictation](https://learn.chatgpt.com/codex/prompting.md) | Dictation and calls are separate modes, and dictation is unavailable during a call. Dictation puts text in the composer so the user can review and edit it before sending | Live voice calls with spoken replies. The plan rules out speech output and an always-listening assistant |
| Blip | GOAL says it isn't a good reference | Nothing | All of it |

Wispr Flow has no screens on Mobbin (`search_screens` "Wispr Flow dictation", 2026-10-22, returned other apps only), and Dots is not a dictation product. The Mobbin board in section 8 covers the in-composer pattern instead.

## 3. Where it lives

No new destination. Voice belongs to the text field.

| Entry | What it does |
| --- | --- |
| Hold right ⌥ while a Hull text field has focus | Push to talk. Recording starts on press and stops on release. Release never submits. Proposed default, not accepted until native accessibility and input acceptance passes. It is the same hold key Halo offers ([Halo guide](https://halo-mac.com/guides/dictation-any-app-mac/), read 2026-10-22). Wispr's Mac default is Fn, and setup uses ⌃⌥ only on a Mac without an Fn key ([Wispr setup guide](https://docs.wisprflow.ai/articles/3152211871-setup-guide), read 2026-10-22). Not ⌃⌥, because it is the VoiceOver modifier. Not Fn, which macOS owns for system dictation and the emoji picker. V0 confirms GPUI can tell right ⌥ from left and sees a modifier-only key-up reliably. If it can't, the key is user-set with no default, and the mic button is the path |
| `mic` button at the right end of each inventoried field | Click to start, click again to stop. For long dictation without holding a key. Focus order puts it after the field |
| Cmd-K "Dictate into this field" | Same as clicking the button. Listed only when a dictatable field has focus |
| Escape while recording or transcribing | Cancel. Nothing is inserted. Escape does not also close the sheet or popover underneath |

If no text field has focus, the hold key does nothing and the mic button does not exist. Hull never guesses a target. The terminal (seat detail Terminal tab) has no mic button, and the hold key does nothing there. That follows the plan's no-injection rule. A future terminal path would need the protected input lease and its own brief.

## 4. States

The field keeps its normal look. Voice state sits in a 24 px strip directly under the field, aligned to the field's left edge, `type_meta`, on `surface`. The strip appears only when voice is active or has something to say.

| State | Strip | Field and button |
| --- | --- | --- |
| Ready | Hidden | `mic` icon, `text_muted`. Tooltip "Dictate (hold right ⌥)" |
| Recording | `mic` icon in `status_error` (U2a 8 px glyph), "Listening · 0:07", then right-aligned "Release to finish · esc Cancel" in keycaps | Button becomes `square` (stop). A 2 px `border_strong` outline around the field marks it as the destination |
| Transcribing | "Transcribing…" in `text_muted`, "esc Cancel" | Field read-only until done, so typed text can't race the insertion. Outline stays |
| Inserted | "Dictated {n} words · ⌘Z Undo" for 4 s, then hidden | New text sits at the caret, replacing any selection, as one undo step. Nothing is sent |
| Cancelled | "Cancelled. Nothing was added." for 2 s | Field unchanged |
| Nothing heard | "Didn't catch anything. Try again." | Field unchanged |
| Too long | At the V0 limit: "Stopped at {limit}. Transcribing what was recorded." | Recording ends by itself and goes to Transcribing |
| Target changed | See 4.1 | |
| Permission denied | `circle-alert` in `status_error`, "Hull can't use the microphone." Text button "Open System Settings" | Button shows `mic-off`. Typing still works |
| No microphone | "No microphone found." | `mic-off` |
| Device lost while recording | "Microphone disconnected. Transcribing what was recorded." | Goes to Transcribing with what it has |
| Model missing | "Voice needs a speech model ({size}). Download…" text button, which opens the consent sheet in 4.2 | `mic-off`. Never downloads without that sheet |
| Model broken | "The speech model failed its check. Reinstall…" | `mic-off` |
| Engine busy | "Still transcribing the last one." | New press ignored, no second microphone |
| Engine error | "Couldn't transcribe. Nothing was added." with Retry if the audio is still held in memory | Field unchanged |

Recording uses `status_error` red on purpose. A live microphone deserves the alarm colour, and U2a's red means "look at this now". The word "Listening" carries it in grayscale. Mistral and ChatGPT use the same idea, with a red dot and timer or a live waveform in the composer ([Mistral Le Chat](https://mobbin.com/screens/7411b9f0-68ad-4585-98bb-d3b13384de4b), [ChatGPT](https://mobbin.com/screens/874aee2b-7f1c-4a52-9751-c36de1f13b01)). Hull shows no waveform, because it is decoration and fails Reduce Motion. The timer shows the mic is live.

### 4.1 Target changed

The text binds to the field that had focus when recording started, pinned by project, seat, seat generation and target field (for an inbox reply, the request and its revision). If any of those changed, if the field was closed, its inbox request changed revision or was answered elsewhere, or the user typed in it during transcription, Hull does not insert. Instead a card appears in place of the strip (`raised`, radius 6):

```text
Dictated text wasn't added: the question changed while you were speaking.
"Use the staging database for the migration test."
[Insert anyway]  [Copy]  [Discard]                                  esc
```

- Insert anyway inserts into the same field if it still exists, as one undo step. Hidden when the field is gone.
- The card stays until the user picks an option. It is never moved into whichever field now has focus.
- This mirrors Pour's "Nowhere to paste?" card ([Pour README](https://github.com/Arpit1899/Pour), read 2026-10-22), where text that has no target waits with a Copy button instead of being lost.

### 4.2 Model download consent

This is a sheet, built like the M4 import sheet. Title "Download speech model". Body: the model name, size, license, where it comes from, "Audio stays on this Mac. Nothing is uploaded." and the checksum line "Hull checks the file before using it." Buttons Cancel (default) and Download. Progress is determinate with Cancel, and a cancelled download leaves nothing half-installed. If V0 accepts a cloud option, it gets its own separate consent with "Audio leaves this Mac" in the first line. It is never a fallback.

## 5. Inbox

The inbox answer field is a normal dictatable field. Two rules matter more here:

- Release fills the answer field only. Sending the answer is still the user's explicit Send. The strip's Inserted line adds "Review, then send."
- If the request changes while recording, 4.1 applies, with the reason "the question changed while you were speaking".

## 6. Keyboard and VoiceOver

- **Keyboard**: everything in sections 3 and 4 works without a mouse. Tab reaches the mic button after the field. Focus is visible throughout (C4). The 4.1 card takes focus when it appears, Escape there means Discard, and focus returns to the field.
- **VoiceOver**: the button reads "Dictate, button" or "Stop dictating, button". Starting announces "Listening". Stopping announces "Transcribing", then "Added {n} words" or the error text. The 4.1 card is announced as an alert with its reason. The hold key must not collide with the VoiceOver modifier (⌃⌥ or Caps Lock), and the button's toggle path works with VoiceOver on.

## 7. Privacy copy

- Settings line: "Audio is processed on this Mac and deleted after transcription." This must be true of the V0 selection before it ships. If it isn't, the line changes, not the behavior hidden behind it.
- No transcript or audio in diagnostics, matching the plan. Error text names the state, never the words.

## 8. Reference board

Every Mobbin screen below came back from `search_screens` (platform web) on 2026-10-22 and was viewed at full resolution.

| Use | Reference | What to take | What not to take |
| --- | --- | --- | --- |
| Recording inside the composer | [Mistral Le Chat](https://mobbin.com/screens/7411b9f0-68ad-4585-98bb-d3b13384de4b). Query: "chat composer voice dictation recording in progress with waveform and stop button". The composer becomes a recorder with a cancel button, a red dot, "00:05" and a send arrow | Red dot plus elapsed time as the live signal, with cancel on the left | The send arrow during recording. Hull never sends from voice |
| Cancel and accept in the field | [ChatGPT composer](https://mobbin.com/screens/874aee2b-7f1c-4a52-9751-c36de1f13b01). Same query. The composer shows a live waveform with ✕ and ✓ at the right end | Cancel and finish in the same place as the field, text lands in the composer for review | The waveform (motion, no information) |
| Prompt to speak | [Grok voice](https://mobbin.com/screens/5b28e79b-ddd9-4878-b42e-411826249478). Same query. "You may start speaking" over an idle composer with Stop | The plain-words readiness line | Voice conversation mode |
| Dictated text stays editable | [OpenAI Platform audio prompt](https://mobbin.com/screens/3b5178e8-4abf-4339-9c14-6e04fd9cad9b). Same query. The input holds editable text "Quiet beach in Maldives" with a "00:55" recording chip and a mic below | Transcript as ordinary editable text before any send | The Generate action next to the recorder |
| Microphone permission error | [Heidi](https://mobbin.com/screens/c6bcf0cb-30a8-49b6-aca6-e993a49c74ff). Query: "microphone access blocked error message with instructions to allow". A modal "There was an error starting your recording" with how to allow the microphone | Say what failed and how to fix it, in one sentence | A blocking modal. Hull keeps it inline so typing stays usable |
| Inline permission warning | [Slack record clip](https://mobbin.com/screens/ea7333f6-196c-452d-a095-9d59bd504225). Same query. A warning box inside the dialog, "Can't share your screen", with the settings to check | Inline warning that leaves the rest usable | The amber fill. Hull uses the U2a error glyph and text |

Gap: no inspected screen shows push-to-talk with a key, or text held back because its target changed. Sections 3 and 4.1 are Hull's own design, built from Wispr's documented behavior and Pour's copy card. V6 proves them natively.

## 9. Acceptance checklist (V4, graded during V5 and V6)

| # | Check | Pass rule |
| --- | --- | --- |
| V4-1 | Tokens | Every value maps to a U2a token. Only `mic`, `mic-off`, `square` are new icon uses (C3). |
| V4-2 | Contrast and themes | C1, C2, C7, C8 on the strip, the destination outline, the 4.1 card and the consent sheet, in both themes. |
| V4-3 | Mic state unmistakable | In grayscale and at 25% scale, a recording field is distinguishable from an idle one by the word "Listening", the stop icon and the outline (C10). |
| V4-4 | No accidental submit | In every inventoried input, key release, the stop button and Insert anyway never send, answer or approve. Verified against the event log in V6. |
| V4-5 | Destination | Recording shows the outline on the starting field. A target change produces the 4.1 card, never insertion elsewhere. |
| V4-6 | Keyboard | Hold right ⌥, release, Escape to cancel, Tab to the mic button, ⌘Z undo of the whole insertion, 4.1 card by keyboard, focus visible (C4). Escape cancels voice without closing the surface underneath. |
| V4-7 | VoiceOver | Section 6 labels and announcements, toggle path usable with VoiceOver on. |
| V4-8 | Minimum size | At 760 x 480 the strip and the 4.1 card fit under the inbox answer field without clipping (C5, C6). |
| V4-9 | Reduce Motion | No waveform or pulsing. The timer changes text only (C9). |
| V4-10 | Copy | Section 4 words only, sentence case, no em dashes (C13). |
| V4-11 | States | Every row in section 4 plus 4.1 and 4.2 screenshotted in both themes on the release app, with a real microphone for recording states. |
| V4-12 | Privacy | No screenshot, log line or diagnostic shows dictated words outside the field and the 4.1 card. |
| V4-13 | Reference comparison | V6 walks the Wispr flow (hold, speak, release, text at caret, Escape cancels) and the Dots/ChatGPT flow (text lands for review, not sent) in Hull, and records where Hull matches, differs on purpose (section 2), or falls short. |

Unverified: no slice 08 UI exists, and no engine is chosen. Right ⌥ as the hold key needs V0's check of left/right modifiers and modifier-only key-up in GPUI. Latency, accuracy and the privacy line depend on V0's measured selection.
