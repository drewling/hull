# What Hull has learned

User job: "See what Hull thinks I want, and fix it." Beliefs about how the user decides, with the evidence behind each, correctable and forgettable. Product shape is in [ia.md](../ia.md) and `docs/design/screens/` user model notes. This file is the build target for the Slice 11 learned fixes. Keep what ships: the beliefs list, evidence preview with Show all and Show fewer, Correct, Forget source, the learning-off line.

Learned has one app-wide home in the sidebar after Routines, outside the project tree. Do not repeat it under each project. The page must identify the scope of beliefs and preserve project-specific learning controls; an app-wide entry does not merge project data or silently change its scope. If a project is required and none is available, show why the destination is unavailable rather than leaving a dead control.

## Breadcrumb

Title area reads "Learned" as the page title. A breadcrumb is only shown inside a nested view (a belief), as "Learned" then a `ChevronRight` icon at 12 px in `text_faint`, then the belief name. The chevron is an icon, never a typed character, and "Learned" is a link with hover and focus. The top level has no breadcrumb.

## Belief list and detail

List rows 36 px, belief text truncating, a muted `META_SIZE` source tag (Hull inferred) and confidence in words. Detail: the belief, its scope (Everywhere or a project), Answers and sources with a three item preview, then actions in a "Belief actions" menu: Correct, Forget source. Destructive actions are last, in `status_error` text, behind a confirm ("Forget this source?").

## Update now

One control, ghost small, in the header right slot, label "Update now".
- Ready: normal ink.
- Running: label "Updating…", disabled with the loader, the rest of the page stays usable.
- Hidden only when learning is off and no active revision exists. Keep the Model/Update row visible while loading or after failure, and while an active revision exists. If learning is off in those states, show the existing disabled reason.
- Failed: muted line "The rebuild task could not finish. Check the project, then try Update now again." with the control enabled. Success: "Updated. Hull will use this from now on." that clears after the next interaction.

## Keymap link

Any link to Settings, Shortcuts reads as text with an underline on hover, `accent` ink, a focus ring, and sits in the footer of the page at `META_SIZE`, not inline in a sentence mid-row.

## States

- **Empty.** "Nothing learned yet" and one muted line, no button, no icon. Hull learns from corrections and what it has seen. There is no import path: Import decisions was removed. The page content is one centred column, max width 720, same side padding as Settings, so the Scope control stays beside its label at any window width.
- **Loading.** Skeleton list rows. "Loading what Hull has learned…" is the accessible label.
- **Error.** "Couldn't load what Hull has learned." with ghost small Retry in place of the list.
- **More evidence.** When the Runtime reports a next page, an outline small "Load more evidence" button sits under the evidence rows, disabled while the page or a change is busy. Loading shows "Loading more evidence…" in its place. Failure, including a stale cursor, shows "Couldn't load more evidence." with Retry and keeps every row already loaded. A scope or belief switch drops a late page.
- **Scrolling.** The page is one scroll viewport. "Show all N" and "Show fewer" keep the focused button on screen after the list grows or shrinks.
- **Choices unavailable / changed elsewhere.** Keep existing copy, one muted line.

## Keyboard

Tab follows Scope, Learn, Suggest, Update when visible, then the belief list and detail actions. When Update is hidden, Tab skips it from Suggest to the belief list. Backwards Tab follows the same route in reverse.

## Evidence

Window-only light and dark frames from the shared dev build: populated, nested with breadcrumb, Update now in ready, running, disabled and failed states, empty, loading, error. Stills cannot prove motion.

Code: `crates/app/src/user_model_view/`.

## Empty and evidence wording (Slice 06 honesty rule)

No scored labels exist yet. Manual Inbox answers and corrections feed the model through Hull's project journal; the screen must not claim a measured quality result.

- **Subtitle.** "How you decide, from past decisions and corrections." (as shipped). Do not imply that the model suggests Inbox answers; proposed answers remain deferred.
- **Empty.** As in States above: "Nothing learned yet", one muted line, no "Go to Inbox" button.
- **Confidence chip.** Show what is true: "Not yet checked" while no scored labels exist. Do not show Supported or Tentative as if validated.
- **Evidence rows.** Each carries its origin chip (Corrected by you, Hull inferred) and its age in the shared compact format from `format.rs` (`now`, `5m`, `3h`, `2d`, `4mo`, `1y`), recalculated on render. The exact local date and time is the row tooltip. Evidence rows are not a stepped list: they stay Tab stops with their existing expand control, and Enter or Space toggles it. Only the belief list steps with `list_nav.rs`. Preview three, "Show all N" and "Show fewer" keep their focus ring. Empty evidence reads "No evidence recorded" with no Show all.
- **Evidence frames.** SIMULATED annotated mock at `~/.jcode/scratch/learned2/learned-empty-evidence-annotated.png`, drawn over QA's learned frame header, not a running screen. Real frames from the shared dev build are needed.
- **Reference.** zedis `src/views/account.rs` (`render_token_rows`): an empty list is one muted small line, no illustration, rows are name, muted meta, inline ghost action. Same restraint here: one muted title and line, one ghost button. Learn pattern only, no code copied.

## Long text and keyboard (Slice 06 regrade)

- **Long belief.** List rows truncate to one line with the full text as the tooltip. The detail wraps the belief, never truncates it, and the page scrolls as one column.
- **Keyboard.** Up and Down move between belief rows, Enter opens detail, Esc returns to the list with the same row focused. Correct opens the editor with the text selected, Esc cancels without changes.
- **Frames.** Light and dark: a long belief in list and detail, and the Correct editor open.
