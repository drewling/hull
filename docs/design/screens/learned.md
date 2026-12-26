# Learned

Job: See the global profile Hull has learned from answers and corrections, and control what it retains.

## Layout

The page is titled "Learned" and follows [Settings](settings.md): a scope explanation, the learning toggle,
Profile prose with Update now, Reset profile and the evidence list. Settings scrolls as one
column. The profile is body text, at most 560pt wide. Anything about the profile's state (learning off,
out of date) is said once, on the line beside Update now. Each evidence row shows two lines at most; selecting
the text shows all of it. Forget sits on the first line. Selecting Forget replaces that
row's action with Confirm and Cancel, so the affected evidence stays visible. Reset asks for
confirmation before forgetting all evidence and clearing the profile.

Each profile point is a row. Tell Hull shows on the row under the pointer or with keyboard focus; it opens Hull chat with the point quoted in the composer. Hull records what the user says as a correction and rewrites the profile, and the correction appears under "What this is based on".

## States

| State | What shows |
|---|---|
| Loading | "Loading profile…" |
| Empty | With no profile and no evidence: the shared empty state with the sparkles icon, "Nothing learned yet" and "As you answer questions and override choices, Hull will start to build a profile here."; there is nothing to rebuild, so no Update now is shown, and Reset profile is disabled. With only one of the two present, the empty half reads "No profile yet." (under Profile) or "No evidence yet." (under Evidence). |
| Learning paused | One muted line: "Learning is off, so this profile can’t be updated." Update now is disabled. |
| Rebuild needed | When learning is on: "Hull won’t use this profile until you update it." |
| Updating | "Updating profile…" while the change runs; prevent another mutation. |
| Failure | Show the actual operation failure or "Could not load the profile. Try again." |
| Forget | Keep the selected evidence text beside its Confirm and Cancel controls; another row is not implicitly selected. |
| Reset | Confirm and Cancel follow "Reset the profile and forget all evidence?"; disable Reset when the prose and evidence are both empty. |
| Long text | Profile and evidence wrap within the column. |

## Keys

Tab and Shift-Tab reach the learning control, actions, and each evidence row and its action in order. Enter or Space on a row expands or collapses it. Enter or
Space activates a focused Forget, Confirm or Cancel; opening a confirmation moves focus to Confirm,
and Cancel or Escape returns focus to the same evidence action. A confirmation never mutates data
until the user confirms it.
