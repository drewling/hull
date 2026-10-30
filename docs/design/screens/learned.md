# What Hull has learned

User job: "See what Hull thinks I want, and fix it." Beliefs about how the user decides, with the evidence behind each, correctable and forgettable. Product shape is in [ia.md](../ia.md) and `docs/design/screens/` user model notes. This file is the build target for the Slice 11 learned fixes. Keep what ships: the beliefs list, evidence preview with Show all and Show fewer, Correct, Forget source, import, the learning-off line.

References: Linear settings pages (quiet two-pane list and detail), Apple Settings detail panes, Zed settings rows. Learn only from Zed.

## Breadcrumb

Title area reads "Learned" as the page title. A breadcrumb is only shown inside a nested view (a belief or an import), as "Learned" then a `ChevronRight` icon at 12 px in `text_faint`, then the belief name. The chevron is an icon, never a typed character, and "Learned" is a link with hover and focus. The top level has no breadcrumb.

## Belief list and detail

List rows 36 px, belief text truncating, a muted `META_SIZE` source tag (Hull inferred, Imported) and confidence in words. Detail: the belief, its scope (Everywhere or a project), Answers and sources with a three item preview, then actions in a "Belief actions" menu: Correct, Forget source. Destructive actions are last, in `status_error` text, behind a confirm ("Forget this source?").

## Update now

One control, ghost small, in the header right slot, label "Update now".
- Ready: normal ink.
- Running: label "Updating…", disabled with the loader, the rest of the page stays usable.
- Disabled for a reason (learning off, no project): disabled and a visible muted line next to it says why ("Learning is off"). A disabled control always has its reason on screen or in a tooltip, never silent.
- Failed: muted line "The rebuild task could not finish. Check the project, then try Update now again." with the control enabled. Success: "Updated. Hull will use this from now on." that clears after the next interaction.

## Keymap link

Any link to Settings, Shortcuts reads as text with an underline on hover, `accent` ink, a focus ring, and sits in the footer of the page at `META_SIZE`, not inline in a sentence mid-row.

## States

- **Empty.** "Answer a few questions in the Inbox and Hull learns how you decide." with a ghost small "Go to Inbox".
- **Loading.** Skeleton list rows. "Loading what Hull has learned…" is the accessible label.
- **Error.** "Couldn't load what Hull has learned." with ghost small Retry in place of the list.
- **Choices unavailable / changed elsewhere.** Keep existing copy, one muted line.

## Keyboard

Up and Down move the list, Enter opens, Esc goes up one breadcrumb level, Tab reaches Update now, then list, then detail actions.

## Evidence

Window-only light and dark frames at the exact head: populated, nested with breadcrumb, Update now in ready, running, disabled and failed states, empty, loading, error. Stills cannot prove motion.

Code: `crates/app/src/user_model_view/`.
