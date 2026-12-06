# What Hull has learned

Job: See the global profile Hull has learned from answers and overrides, and control what it retains.

## Layout

The Settings page contains a global Learned section with a scope explanation, the learning toggle,
Profile prose, Update now and Reset profile actions, and the evidence list. Settings scrolls as one
column. Each evidence row contains its text and a Forget action. Selecting Forget replaces that
row's action with Confirm and Cancel, so the affected evidence stays visible. Reset asks for
confirmation before forgetting all evidence and clearing the profile.

## States

| State | What shows |
|---|---|
| Loading | "Loading profile…" |
| Empty | With no profile and no evidence: the sparkles icon in the rose seat tone, "Nothing learned yet" and "As you answer questions and override choices, Hull will start to build a profile here."; there is nothing to rebuild, so no Update now is shown, and Reset profile is disabled. With only one of the two present, the empty half reads "No profile yet." (in the profile card) or "No evidence yet." (in the evidence list). |
| Learning paused | One muted line: "Learning is paused. Update now is unavailable until learning resumes." Update now is disabled. |
| Rebuild needed | When learning is on, explain that the profile needs rebuilding before it can be used for decisions. |
| Updating | "Updating profile…" while the change runs; prevent another mutation. |
| Failure | Show the actual operation failure or "Could not load the profile. Try again." |
| Forget | Keep the selected evidence text beside its Confirm and Cancel controls; another row is not implicitly selected. |
| Reset | Confirm and Cancel follow "Reset the profile and forget all evidence?"; disable Reset when the prose and evidence are both empty. |
| Long text | Profile and evidence wrap within the column. |

## Keys

Tab and Shift-Tab reach the learning control, actions, and each evidence action in order. Enter or
Space activates a focused Forget, Confirm or Cancel; opening a confirmation moves focus to Confirm,
and Cancel or Escape returns focus to the same evidence action. A confirmation never mutates data
until the user confirms it.
