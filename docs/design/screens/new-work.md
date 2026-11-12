# New work
Job: "Give a project an ad-hoc ask without ceremony." A sheet over the app: write a request, choose a project, Send.
Primary action: Send (Cmd-Enter), the dark neutral arrow button.

## Layout
```
New work                                                   [x]
+--------------------------------------------------------+
| Ask (editable)                                         |
+--------------------------------------------------------+
[Project] [Run now | Schedule] [mic]  [Send]
status line (one line reserved, always)
[Fix a bug] [Review a change] [Explain this project]  (empty ask only)
```
Secondary: Run now/Schedule, voice, examples, slash-command and skill discovery (selecting one fills the ask, never sends). Hull picks the seat and model when the work is accepted; there is no seat or model control here. No mission selector; Schedule is the existing follow-up, not a routine mode.

## States
| State | What shows |
|---|---|
| Empty | Three example chips; clicking fills an editable starter ("Fix this bug: ", "Review the latest change and list any problems.", "Explain how this project is organised and where to start."), focuses the ask, never sends; chips vanish once text exists |
| Project target | Chip names the submission target, which may differ from the sidebar project and never switches it; each project keeps its own unsent draft; none available reads "No project" |
| Provider needed | When the roster has loaded and the host default is unavailable because credentials are missing, show "Connect a provider to start work." with outlined [Connect] and tooltip "Connect a provider first". If configured credential metadata exists but the default is absent or unusable, show "No provider is selected for new work. Open Settings to reconnect a provider." with [Open Settings] and tooltip "Choose a provider first". Unreadable providers: "Couldn't check your providers. Open Settings > Providers." The action opens Settings > Providers and returns with ask and project intact; do not infer a disconnected provider from a missing default. |
| Schedule | Segmented Run now / Schedule, Run now default, tooltips "Run now" and "Run on a schedule"; switching never opens Settings or sends |
| Recording | Stop is the single filled red square (tooltip "Stop recording (Esc)"); line shows pulsing dot, "Recording {m:ss}", "Stop and insert transcript"; Send disabled ("Stop recording first"); examples inert; stopping fills the ask without sending |
| Submitting | Report the real result of the start or schedule path; never claim "Started" or "Queued" early; a failure keeps the ask for correction and never resends silently. Explain admission failure in plain words without model or route names. |
| Narrow or short | The project chip and Run now/Schedule row wraps below 560 px, status wraps to two lines, sheet body scrolls; title, close and Send stay reachable; nothing overlaps; footprint never jumps between states |
| Long content | The project chip truncates first; Target keeps its full value |

## Keys
Cmd-Enter or Send submits (the palette Start action too), Esc closes (while recording, stops and keeps the transcript, a second Esc closes), Tab and Shift-Tab stay inside the sheet, Connect is a Tab stop and returns focus to the recovery button when still needed. Closing never sends a draft.
