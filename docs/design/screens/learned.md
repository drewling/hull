# What Hull has learned

User job: "See what Hull thinks I want, and fix it." Beliefs about how the user decides, with the evidence behind each, correctable and forgettable. Product shape is in [ia.md](../ia.md) and `docs/design/screens/` user model notes. This file is the build target for the Slice 11 learned fixes. Keep what ships: the beliefs list, evidence preview with Show all and Show fewer, Correct, Forget source, import, the learning-off line.

Learned has one app-wide home in the sidebar after Routines, outside the project tree. Do not repeat it under each project. The page must identify the scope of beliefs and preserve project-specific learning controls; an app-wide entry does not merge project data or silently change its scope. If a project is required and none is available, show why the destination is unavailable rather than leaving a dead control.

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

## Multi-page decision import

**Current behavior:** selections over the Runtime's five-file preview window can be previewed page by page, but the App makes that preview read-only. The behavior below is the next target, not shipped support.

- Keep the existing file range and Previous / Next controls. Selection belongs to the page and stays with that page when navigating; bind it to the file path and candidate ID, not the row position. On a fresh preview, clear choices that no longer match, and require the user to select again for changed files. Select all selects only adoptable candidates on the visible page. Navigation never adopts.
- Replace the read-only explanation with an **Adopt selected** action scoped to the visible page. Submit only that page's paths, matching preview and selected candidate IDs in one Runtime call. Keep each call within the existing five-file window; this is a per-call bound, not a limit on the user's file selection. There is no cross-page batch or Adopt all action.
- After Runtime confirms success, mark those candidates adopted in this import session, show the Runtime-confirmed decision count, keep the remaining pages available and refresh the model revision before another adoption. Do not clear the whole file selection after one page succeeds.
- If a page fails, keep its selection and show that the page was not adopted. Earlier successful pages remain adopted; do not claim the whole selection was rolled back or unchanged. If a file changed since preview, require a fresh preview of that page before retrying. Never claim a page succeeded until Runtime confirms it.
- Preserve the existing learning-off explanation, no-adoptable-candidates state, page loading, retry and keyboard navigation. Keep page status and errors visible and announced to assistive technology.

## Keyboard

Up and Down move the list, Enter opens, Esc goes up one breadcrumb level, Tab reaches Update now, then list, then detail actions.

## Evidence

Window-only light and dark frames from the shared dev build: populated, nested with breadcrumb, Update now in ready, running, disabled and failed states, empty, loading, error. Stills cannot prove motion.

Code: `crates/app/src/user_model_view/`.

## Empty and evidence wording (Slice 06 honesty rule)

No scored labels exist, and no verified path shows Inbox answers feeding the model. The screen must not claim either.

- **Subtitle.** "How you decide, from decisions you import and corrections you make. Hull uses it to suggest Inbox answers." Say "answers" only once Runtime confirms they feed the model.
- **Empty.** "Nothing learned yet", "Import past decisions to give Hull something to learn from." and one ghost small "Import decisions…". No "Go to Inbox" button and no "Answer a few questions in the Inbox" line. This replaces the shipped empty copy.
- **Confidence chip.** Show what is true: "Not yet checked" while no scored labels exist. Do not show Supported or Tentative as if validated.
- **Evidence rows.** Each carries its origin chip (Imported, Corrected by you, Hull inferred) and a date. Preview three, "Show all N" and "Show fewer" keep their focus ring. Empty evidence reads "No evidence recorded" with no Show all.
- **Evidence frames.** SIMULATED annotated mock at `~/.jcode/scratch/learned2/learned-empty-evidence-annotated.png`, drawn over QA's learned frame header, not a running screen. Real frames from the shared dev build are needed.
- **Reference.** zedis `src/views/account.rs` (`render_token_rows`): an empty list is one muted small line, no illustration, rows are name, muted meta, inline ghost action. Same restraint here: one muted title and line, one ghost button. Learn pattern only, no code copied.
