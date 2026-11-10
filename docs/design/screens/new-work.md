# New work
Job: "Give a project an ad-hoc ask without ceremony." A sheet over the app: write a request, choose a project, Send.
Primary action: Send (Cmd-Enter), the dark neutral arrow button.

## Layout
```
New work                                                   [x]
+--------------------------------------------------------+
| Ask (editable)                                         |
+--------------------------------------------------------+
[Project] [Seat · Auto] [Model] [Run now | Schedule] [mic]  [Send]
status line (one line reserved, always)
[Fix a bug] [Review a change] [Explain this project]  (empty ask only)
```
Secondary: seat, model, Run now/Schedule, voice, examples, slash-command and skill discovery (selecting one fills the ask, never sends). No mission selector; Schedule is the existing follow-up, not a routine mode.

## States
| State | What shows |
|---|---|
| Empty | Three example chips; clicking fills an editable starter ("Fix this bug: ", "Review the latest change and list any problems.", "Explain how this project is organised and where to start."), focuses the ask, never sends; chips vanish once text exists |
| Project target | Chip names the submission target, which may differ from the sidebar project and never switches it; each project keeps its own unsent draft; none available reads "No project" |
| Seat | Always "Seat · Auto" or "Seat · {name}", never bare |
| Model loading | "Loading model…" with spinner, no chevron, empty status line; Send enabled only if a model is already chosen |
| Model unavailable | Warning chip "Saved model unavailable", one-sentence reason ("No signed-in provider for this model."), outlined Sign in opens Settings > Providers and returns with ask, seat and model intact; unreadable providers: "Couldn't check your providers. Open Settings > Providers."; Send disabled, tooltip "Choose a model first" |
| Auto route unavailable | Quiet line: "{seat}'s model route is unavailable. Auto picks the seat when the work is accepted." Send stays active |
| Explicit seat route unavailable | "{seat} has no signed-in model. Sign in or choose a model." |
| Schedule | Segmented Run now / Schedule, Run now default, tooltips "Run now" and "Run on a schedule"; switching never opens Settings or sends |
| Recording | Stop is the single filled red square (tooltip "Stop recording (Esc)"); line shows pulsing dot, "Recording {m:ss}", "Stop and insert transcript"; Send disabled ("Stop recording first"); examples inert; stopping fills the ask without sending |
| Submitting | Report the real result of the start or schedule path; never claim "Started" or "Queued" early; a failure keeps the ask for correction and never resends silently |
| Narrow or short | Chip row wraps below 560 px, status wraps to two lines, sheet body scrolls; title, close and Send stay reachable; nothing overlaps; footprint never jumps between states |
| Long content | Project and model chips truncate first; Target keeps its full value |

## Keys
Cmd-Enter or Send submits (the palette Start action too), Esc closes (while recording, stops and keeps the transcript, a second Esc closes), Tab and Shift-Tab stay inside the sheet, Sign in is a Tab stop and returns focus to the chip row. Closing never sends a draft.
