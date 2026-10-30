# Onboarding

Intended, not implemented. User job: "Get from nothing to a running team." Shown at launch only when there are no projects ([ia.md](../ia.md) Launch row). It is a single page, not a wizard with a modal stack. Nothing blocks the app: every step can be skipped and the sidebar and Cmd-K stay live.

Build target: a centred column on `bg`, `COMPOSER_MAX_WIDTH` wide, in the main area beside the normal sidebar. Reference: Zed welcome screen (one calm column of actions), Conductor add-repository (folder first, then go), Linear first-run checklist (steps that tick off). Start from the Hull empty state and the Settings provider rows, not new widgets.

## Layout, top to bottom

1. **Title.** "Start your first team" at `PAGE_TITLE_SIZE`, semibold. One line under it at `BODY_SIZE` muted: "Add a project, connect a model provider, then ask for work. Agents set up the seats."
2. **Three step rows** at `PROJECT_HOME_ROW_HEIGHT`, full width, square, one hairline between. Each row: state icon (14 px: `Circle` muted next, `CircleCheck` muted done), step name at `BODY_SIZE`, one muted `META_SIZE` result or hint, and on the right one control. Same shape as the **Plan item** row in [patterns.md](../patterns.md) (28 px there, 36 px here), reusing that row component.
3. **Footer line** at `META_SIZE` muted: "You can do any of this later from the sidebar or Settings." Right side: a ghost "Skip setup" button.

No illustrations, no hero art, no carousel, no progress bar.

## Steps

| Step | Row text | Control | Done when |
|---|---|---|---|
| 1 Add a project | "Pick the folder your team will work in." | Primary "Add project" (folder picker, same action as File > New project and the sidebar Add project row). No shortcut is assigned here: Cmd-N is New work. One primary on the screen, so it moves to step 2 once step 1 is done. | A project exists. Row shows the folder name and path (middle-truncated). |
| 2 Connect a provider | "Agents need a model provider to run." | "Connect" opens the same provider connect rows as Settings > Providers, inline under the row, not a new dialog. | At least one provider is connected. Row shows its name. |
| 3 Give the team work | "Describe what you want done." | Inline field, placeholder "What should the team do?". Enter sends the ask to Hull, the primary chat, with the new project named. Hull delegates it to seats. | The ask is sent. Onboarding closes and the Hull conversation opens with that turn and its routing rows. |

Seat choice is not a step. Agents create and size the seats the work needs ([sidebar.md](sidebar.md) Display only). Show it as one muted line under step 3 once a project exists: "Seats are set up for you based on the work." No picker, no generate button. If a later slice adds seat templates, it adds a row here.

Steps may be done in any order, but only the first undone step has the primary button. Step 3 goes to Hull, which is the primary chat and delegates project work to seats ([hull.md](hull.md)). The shipped first increment of Hull is chat only and shows a notice that it cannot delegate yet. Until delegation lands, step 3 shows "Not available yet" and the page ends after step 2. Step 3 stays disabled with the hint "Add a project first" until step 1 is done. Provider is not required to submit: if none is connected, submitting shows the Provider-needed error below instead of failing silently.

## Skip and resume

- **Skip a step.** Each row has a quiet "Skip" text button visible on hover and focus, and always in the keyboard order. A skipped row shows "Skipped" muted with "Do now" in place of Skip.
- **Skip setup.** Leaves onboarding for the empty app: the Hull conversation if a project exists, otherwise the empty project state ("No project open", Add project button).
- **Resume.** Progress is derived from real state (projects exist, provider connected), never stored as a flag, so it cannot go stale. If there are still no projects at next launch, onboarding shows again with the done rows ticked. Once a project exists, it never reappears on its own. Settings has no "replay onboarding".
- **Quit mid-flow.** Nothing to save. The unsent step 3 draft follows the normal draft rule (kept across restart).

## States

| State | Shows |
|---|---|
| Fresh, nothing done | Three rows, step 1 primary. |
| Project added | Step 1 ticked with folder name, step 2 primary, step 3 enabled. |
| All done before step 3 | Step 3 primary field focused. |
| Picker cancelled | Nothing changes, no notice. |
| Picker failed | Inline notice under step 1, `META_SIZE` in the limit style: "Could not open the folder picker." plus Retry. |
| Folder not usable (unreadable, already added) | Inline under step 1 with the reason in plain words. Already-added opens that project and ticks the step. |
| Provider connecting | Row shows the shared loader and "Connecting..." Control becomes Cancel. |
| Provider failed | Inline reason from the provider error, Retry and "Skip". Never a raw error string alone. |
| Provider needed (send with none connected) | Inline under the field: "Connect a provider to run agents." with a Connect button. The draft stays. |
| Runtime unavailable | Whole-page notice replacing the rows: "Hull's runtime is not running." with Retry. Offline reading is not possible here, so nothing else is offered. |
| Working | Step rows disabled only while their own action runs. The rest stay usable. |

## Words

Project, provider, seat, team. "Onboarding" is only the internal and IA name. Not "workspace", "repo", "onboarding" or "wizard" in UI copy. No em dashes. Buttons: "Add project", "Connect", "Skip", "Skip setup", "Do now", "Retry".

## Keyboard and a11y

Tab walks rows top to bottom, then Skip setup. Enter activates the row's control. Esc closes an inline provider panel, never the page. Every row has an accessible name that includes its state ("Add a project, done, my-folder"). Focus starts on the primary button of the first undone step. Hover spans the full row.

## Owner and first increment

Recommended owner: slice **04 UI and seat view** (screens and empty states), not 11, because first run is a missing screen rather than polish and 11 is scoped to a pass over existing screens. If main prefers to keep 04 closed, 11 may carry it as one PR, but the spec above is a whole screen and should not be split across slices.

Smallest increment, in this order, each one shippable:
1. **Add project.** The page with step 1 live (reusing the existing picker and `create_project_from_root`), steps 2 and 3 shown but disabled with their hints, plus Skip setup and the picker-failed state. Replaces today's bare "No project open".
2. **Connect provider.** Step 2 live using the existing provider connection options and connect outcome, with the connecting and failed states.
3. **First work.** Step 3 inline field sending to Hull (after Hull delegation lands).

Evidence needed per increment: window-only light and dark frames at the candidate head for fresh, step done, picker or provider failure. Mark fixtures SIMULATED unless from a real fresh host.
