# Onboarding

Intended, not implemented. User job: "Get from nothing to a running team." Shown at launch only when there are no projects ([ia.md](../ia.md) Launch row). It is a single page, not a wizard with a modal stack. Nothing blocks the app: every step can be skipped and the sidebar and Cmd-K stay live.

Build target: a centred column on `bg`, `COMPOSER_MAX_WIDTH` wide, in the main area beside the normal sidebar. Reference: Zed welcome screen (one calm column of actions), Conductor add-repository (folder first, then go), Linear first-run checklist (steps that tick off). Start from the Hull empty state and the Settings provider rows, not new widgets.

## Calmer layout (supersedes the three-row layout below)

Learned from Zeron's real first-run screen and `onboarding.rs` (read, not copied). **This section replaces the "Three step rows" and "Footer line" items under Layout. Where the two disagree, this section wins.** Steps, states, skip and resume, words and keyboard below are unchanged.

1. **One step at a time, large.** Only the first undone step is shown big: step name at `TITLE_SIZE`, one `BODY_SIZE` muted line, and its control. Later steps are one muted `META_SIZE` line each under it ("Connect a provider", "Ask Hull for work"), not rows with controls, hairlines or state icons. Done steps collapse to one muted line with a check and the result (folder name, provider name).
2. **Wide primary.** The step's one primary button is full column width, 36 px high (`CONTROL_HEIGHT` plus 8, a new token `ONBOARDING_PRIMARY_HEIGHT` in `theme.rs`), `CONTROL_RADIUS`, text `on_accent` weight medium. This replaces the small 24 px button in the earlier crop.
3. **Skip setup is a quiet link.** `META_SIZE` muted text, hover to full ink, focus ring, always in the keyboard order, bottom of the column. Not a ghost button. Per-step "Skip" follows the same quiet link style.
4. **Column.** 560 px wide with 40 px side padding, centred, top padding about 96 px. Narrower than the old `COMPOSER_MAX_WIDTH` note.
5. **Sidebar stays the second path.** The sidebar "Add project" row does the same action as step 1.
6. **Not taken from Zeron:** progress dashes, a multi-page wizard, a wallpaper or appearance page. This stays one page.

Crop: `~/.jcode/scratch/onb3/onboarding-vs-zeron.png`. Left is Zeron's real unedited capture, right is a SIMULATED Hull mock of the superseded layout, so treat the numbered notes, not the mock, as the target.

## Layout, top to bottom

1. **Title.** "Start your first team" at `PAGE_TITLE_SIZE`, semibold. One line under it at `BODY_SIZE` muted: "Add a project, connect a model provider, then ask for work. Agents set up the seats."
2. **(Superseded, see Calmer layout.) Three step rows** at `PROJECT_HOME_ROW_HEIGHT`, full width, square, one hairline between. Each row: state icon (14 px: `Circle` muted next, `CircleCheck` muted done), step name at `BODY_SIZE`, one muted `META_SIZE` result or hint, and on the right one control. Same shape as the Plan item pattern.
3. **(Superseded for Skip setup, see Calmer layout.) Footer line** at `META_SIZE` muted: "You can do any of this later from the sidebar or Settings." Right side: a ghost "Skip setup" button.

No illustrations, no hero art, no carousel, no progress bar.

## Steps

| Step | Row text | Control | Done when |
|---|---|---|---|
| 1 Add a project | "Pick the folder your team will work in." | Primary "Add project" (folder picker, same action as the sidebar). One primary on the screen, so it moves to step 2 once step 1 is done. | A project exists. Row shows the folder name and path (middle-truncated). |
| 2 Connect a provider | "Agents need a model provider to run." (proposal awaiting Tayo) | "Connect" opens an existing supported provider connection flow inline; do not link to unbuilt Settings pages. | A connection outcome confirms a provider is connected. Row shows its name. |
| 3 Ask for work | "Tell Hull what you want done." | Composer-style field inline: placeholder "What should the team do?". Enter sends the message to the Hull conversation. | First message sent to Hull. Onboarding closes and the Hull conversation opens with that turn. |

Seat choice is not a step. Agents create and size the seats the work needs ([sidebar.md](sidebar.md) Display only). Show it as one muted line under step 3 once a project exists: "Seats are set up for you based on the work." No picker, no generate button. If a later slice adds seat templates, it adds a row here.

Steps may be done in any order, but only the first undone step has the primary button. Step 3 stays disabled with the hint "Add a project first" until step 1 is done. Provider is not required to send: if none is connected, sending shows the Provider-needed error below instead of failing silently.

## Skip and resume

- **Skip a step.** Each row has a quiet "Skip" text button visible on hover and focus, and always in the keyboard order. A skipped row shows "Skipped" muted with "Do now" in place of Skip.
- **Skip setup.** Leaves onboarding for the empty app: Hull conversation if a project exists, otherwise the empty project state ("No project open", Add project button).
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
| Provider connecting | Row shows the shared loader and "Connecting…". Show Cancel only when the connection flow supports it. |
| Provider failed | Inline reason from the provider error, Retry and "Skip". Never a raw error string alone. |
| Provider needed (send with none connected) | Inline under the field: "Connect a provider to run agents." with a Connect button. The draft stays. |
| Runtime unavailable | Whole-page notice replacing the rows: "Hull's runtime is not running." with Retry. Offline reading is not possible here, so nothing else is offered. |
| Working | Step rows disabled only while their own action runs. The rest stay usable. |

## Words

Project, provider, seat, team. Not "workspace", "repo", "onboarding" or "wizard" in UI copy. No em dashes. Buttons: "Add project", "Connect", "Skip", "Skip setup", "Do now", "Retry".

## Interaction wording decision

These are labels and state messages, not evidence that the screen or Settings provider surface exists. Keep the existing proposed product-description copy separately subject to Tayo's approval below.

- Steps: "Add a project", "Connect a provider", "Ask for work". Actions: "Add project", "Connect", "Skip", "Skip setup", "Do now", "Retry". Folder picker failure: "Could not open the folder picker." Offer Retry. Picker cancellation leaves the step unchanged.
- Provider not connected: "Not connected" with "Connect" when a supported connect action is actually available. Connecting: "Connecting…". Offer Cancel only if cancellation is supported.
- Connected: "{provider} connected" only after the connection outcome confirms it. If the existing default remains selected, say "{provider} connected. Your current route is unchanged." Offer "Use {provider}" only through the real explicit route-selection action. Do not say the provider will accept requests based only on local metadata.
- Connection failure: "Could not connect {provider}. Try again." Show a safe specific reason when known and Retry when available. Do not label an undifferentiated failure as cancellation.
- Missing or expired sign-in, only when established: "Sign in to {provider} again." Action: "Sign in" when supported. If connection succeeds but settings refresh fails, say "{provider} connected, but provider settings could not refresh." Offer "Refresh settings" when that action exists; do not claim ready or change the selected route silently.
- Keep the unsent draft through failures and route changes. Do not direct a user to Settings > Providers until that destination is actually implemented.

### Product-description copy awaiting Tayo

The proposed title "Start your first team", introduction "Add a project, connect a model provider, then ask for work. Agents set up the seats.", provider explanation "Agents need a model provider to run.", and seat promise "Seats are set up for you based on the work." describe Hull or its behavior. They are design proposals, not product-partner-approved replacement copy. Preserve current visible product wording until Tayo decides; do not assert automatic seat creation before it is implemented.

## Keyboard and a11y

Tab walks rows top to bottom, then Skip setup. Enter activates the row's control. Esc closes an inline provider panel, never the page. Every row has an accessible name that includes its state ("Add a project, done, my-folder"). Focus starts on the primary button of the first undone step. Hover spans the full row.

## Owner and first increment

Recommended owner: slice **04 UI and seat view** (screens and empty states), not 11, because first run is a missing screen rather than polish and 11 is scoped to a pass over existing screens. If main prefers to keep 04 closed, 11 may carry it as one PR, but the spec above is a whole screen and should not be split across slices.

Smallest increment, in this order, each one shippable:
1. **Add project.** The page with step 1 live (reusing the existing picker and `create_project_from_root`), steps 2 and 3 shown but disabled with their hints, plus Skip setup and the picker-failed state. Replaces today's bare "No project open".
2. **Connect provider.** Step 2 live using the existing provider connection options and connect outcome, with the connecting and failed states.
3. **First work.** Step 3 inline field sends the first ask to Hull, the primary surface.

Evidence needed per increment: window-only light and dark frames at the candidate head for fresh, step done, picker or provider failure. Mark fixtures SIMULATED unless from a real fresh host.

## Exact values for UI1 (build from these, no guessing)

Tokens come from `theme.rs`. New tokens are marked NEW and go in `theme.rs`. Words are product-partner's final copy above.

**Page.** Column 560 px wide, 40 px side padding, centred, 96 px top padding, `bg`. Column items are separated by `spacing::LG` (24). Title "Start your first team" `PAGE_TITLE_SIZE` semibold `text`, one line, then `spacing::XS` and the intro `BODY_SIZE` `text_muted`, wrapping to the column.

**Active step block** (first undone step only), `mt(spacing::XL)`:
- Step name `TITLE_SIZE` semibold `text`. Under it, `spacing::XXS` gap, one `BODY_SIZE` `text_muted` line.
- Control area `mt(spacing::MD)`. Primary button full width, `ONBOARDING_PRIMARY_HEIGHT` 36 px (NEW, `CONTROL_HEIGHT` + 8), `CONTROL_RADIUS`, kit primary, label `BODY_SIZE` medium `on_accent`. Hover, pressed, focus come from the kit primary. Disabled is the kit disabled primary, label unchanged, reason line under it.
- Reason or status line under the control, `mt(spacing::XS)`, `META_SIZE`. Colours: info `text_muted`, failure `status_error`, needs sign in `status_waiting`.

**Later steps.** One line each under the active block, `mt(spacing::MD)`, `META_SIZE` `text_muted`, no icon, no hairline. Done steps sit above the active block, one line, `META_SIZE` `text_muted`, a 12 px `Check` icon in `text_muted`, `spacing::ICON_GAP` to the text, result in `text` ("my-folder", "Anthropic connected"). Done lines are `h(20)`, stacked with `spacing::XXS`.

**Skip.** Per-step "Skip" and the footer "Skip setup" are text-only, `META_SIZE`, `text_muted`, hover `text`, focus uses the shared `keyboard_focus_ring`, `CONTROL_RADIUS`, 24 px hit height, `px(spacing::XS)`. Per-step Skip sits right-aligned on the step name line. "Skip setup" is the last item, centred, `mt(spacing::XL)`. A skipped step shows "Skipped" `META_SIZE` `text_faint` and a "Do now" text link in the same style.

**Provider step, five states.** The control and status line change, the block layout does not. Provider name is from the connect outcome, never guessed.

| State | Primary control | Status line (META) |
|---|---|---|
| Not connected | primary "Connect" | none, the sentence under the step name explains it |
| Connecting | primary "Connecting…" disabled, `WAITING_MARK_INLINE_SIZE` waiting mark left of the label, `spacing::ICON_GAP` | muted "Connecting…" only if the label is not enough, show Cancel (quiet link, right of the status) only if the flow can cancel |
| Connected | block collapses to a done line "{provider} connected" | if the default route is unchanged, the done line carries a second muted line "Your current route is unchanged." and an outline small "Use {provider}" only if the real route action exists |
| Failed | outline "Retry" (not primary), "Skip" stays | `status_error`: "Could not connect {provider}. Try again." plus a safe reason on the next line, `text_muted`, when known |
| Sign in again | primary "Sign in" when supported | `status_waiting`: "Sign in to {provider} again." |
| Connected, refresh failed | done line "{provider} connected" | `status_waiting`: "{provider} connected, but provider settings could not refresh." and a ghost small "Refresh settings" when that action exists |

**Add project failures.** Under the primary, `META_SIZE` `status_error`: "Could not open the folder picker." with outline small "Retry" to the right, same line when it fits. Cancel shows nothing.

**Step 3.** Composer-style field in the block: `raised` fill, 1 px `border`, `SURFACE_RADIUS`, `p(spacing::SM)`, `COMPOSER_INPUT_SIZE`, min height 72, placeholder "What should the team do?". Send is the 28 px round accent button bottom right, as in Hull chat. Disabled hint "Add a project first" `META_SIZE` `text_muted` under the field.

**Runtime unavailable.** Replaces the whole block: "Hull's runtime is not running." `TITLE_SIZE` semibold, outline "Retry" under it, `spacing::MD`.

**Focus and keyboard.** Tab order: active primary, active Skip, later-step "Do now" links, "Skip setup". Focus starts on the active primary. Enter activates. Esc closes only an inline provider panel. Tooltips: none needed, every control is labelled. Accessible name for done lines "Add a project, done, {folder}".

**Frames.** Window-only light and dark: fresh, project done, provider failed, provider sign in again, narrow (about 700 px).
