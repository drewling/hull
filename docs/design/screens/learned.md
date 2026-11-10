# What Hull has learned

Job: "See what Hull thinks I want, and fix it." Beliefs about how the user decides, each with its evidence, correctable and forgettable. Product shape is in [ia.md](../ia.md).
Primary action: Correct on the selected belief (opens the editor with the text selected).

## Layout

```text
Learned                                        [Update now]
How you decide, from past decisions and corrections.
Scope  Learn  Suggest                   (one 720 max column)
 belief row (36 px, truncated)  Hull inferred  Not yet checked
 ...
Detail: belief, scope (Everywhere or a project), [Belief actions: Correct, Forget source]
 Answers and sources: 3 evidence rows, Show all N / Show fewer, Load more evidence
Footer: Settings, Shortcuts link
```
Home is one app-wide sidebar entry after Routines, not repeated per project; the page names its scope and never merges project data, and if a project is required but none exists it says why. Breadcrumb "Learned > belief name" only inside a belief (chevron icon, "Learned" is a link). Forget source is last, in error colour, behind "Forget this source?". No import path and no "Go to Inbox" button. Never claim measured quality or that Hull suggests Inbox answers.

## States

| State | What shows |
|---|---|
| Empty | "Nothing learned yet" and one muted line (Hull learns from corrections and what it has seen). No button, no icon. |
| Loading | Skeleton rows, accessible label "Loading what Hull has learned…". |
| Error | "Couldn't load what Hull has learned." with ghost Retry in place of the list. |
| Update now | Ghost small, header right. Running: "Updating…" disabled with loader, page usable. Failed: "The rebuild task could not finish. Check the project, then try Update now again." with control enabled. Success: "Updated. Hull will use this from now on." until next interaction. Hidden only when learning is off and no active revision exists; otherwise visible, showing the disabled reason if learning is off. |
| Confidence | "Not yet checked"; never Supported or Tentative. |
| Evidence row | Origin chip (Corrected by you, Hull inferred), compact age (now, 5m, 3h, 2d, 4mo, 1y), exact date as tooltip, expand control. None: "No evidence recorded", no Show all. |
| More evidence | "Load more evidence" under rows, disabled while busy; "Loading more evidence…"; failure "Couldn't load more evidence." with Retry, loaded rows kept. A scope or belief switch drops a late page. |
| Long belief | List row truncates to one line, full text in tooltip; detail wraps it, page scrolls as one column. |
| Unavailable / changed elsewhere | One muted line. |

## Keys

Tab: Scope, Learn, Suggest, Update now (skipped when hidden), belief list, detail actions; Shift-Tab reverses. Up/Down move between beliefs, Enter opens detail, Esc returns to the same row. Evidence rows are Tab stops, Enter or Space expands. Show all and Show fewer keep focus on screen. Esc in the Correct editor cancels unchanged.
