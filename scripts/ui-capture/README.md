# UI capture

Run `scripts/ui-capture/dev.sh build` from the branch you want to capture. Local branches share one signed Dev build. If another checkout replaces it, rebuild your branch before taking the shot. For a capture of the main CI build, set `HULL_DEV_TARGET="$HOME/.hull-target-dev"`. Capture uses a private scratch data directory and home directory.

```sh
scripts/ui-capture/dev.sh shot ~/.jcode/scratch/frames/mine scripts/ui-capture/workbench.scn dark 1280x1000
```

`shot` prints the configured app binary SHA and build time, creates and seeds a private scratch data directory through the shared Runtime example, then writes PNGs to the output directory. Set `HULL_CAPTURE_WORK_PLAN=working` for a working step with a long title, or `error` for a malformed scratch plan. `workbench.scn` is the standard offscreen scenario. The scratch directory is intentionally not caller-selectable: `shot` rejects app-supplied `--data-dir` arguments, and the internal `capture.sh` worker accepts only a directory created by `dev.sh`. This prevents a capture from reading or modifying normal Hull data. For a real no-project scratch store, use `HULL_CAPTURE_EMPTY_HULL=1` with `scripts/ui-capture/empty-hull.scn`; do not combine it with an Away fixture. For collapsed-success transcript tool rows, use `HULL_CAPTURE_TOOL_ROWS=1` with `workbench.scn`; it seeds a message action and an authoritative project-list count in the scratch transcript. This selector cannot be combined with Code Block, Empty Hull, or Away fixtures. For the local Markdown viewer, use `HULL_CAPTURE_VIEWER=1` with `file-viewer.scn` on a build containing the viewer; the link and file exist only in the invocation's scratch directory. This selector requires the seeded Builder transcript, so do not combine it with Empty Hull or delegation fixtures. Use `HULL_CAPTURE_VIEWER=unsupported` to seed a local ZIP instead, or `HULL_CAPTURE_VIEWER=read-error` to link to an absent Markdown file in the scratch project and show the read error. At 760x480 use `file-viewer-narrow.scn`, which selects Builder from the compact rail.

For an image preview, set `HULL_CAPTURE_VIEWER=image` with `file-viewer.scn`; the scratch fixture copies the existing Hull icon into its project without contacting a provider. Set `HULL_CAPTURE_VIEWER=pdf` with `file-viewer-pdf.scn` for a four-page PDF opened on page 2.

For the Viewer read error, use `HULL_CAPTURE_VIEWER=read-error` with `file-viewer-read-error.scn` at 760×800. During its pause, inspect the “Open this file in Hull?” prompt and the seeded missing `viewer-preview.md` path; an authorized operator must choose Open. The scenario never accepts the prompt and fails if the Viewer Retry does not appear. It uses only the freshly seeded scratch data directory.

Use `hover:x,y` to move the pointer without clicking before a `shot`. Coordinates are logical window points, as for `click:x,y`. Use `down:x,y`, `shot <name>`, and `up:x,y` to capture a held pointer press before release. Follow `hover:x,y` with `scroll <dx> <dy>` on its own line to send a scroll wheel event at that position; for example, `scroll 0 -240` scrolls down by 240 logical pixels. `click-button <accessible name>` activates exactly one visible enabled button and fails if the name is ambiguous. After a `tab`, `wait-for-focused-button <accessible name>` verifies app focus before the next shot; it does not check native macOS focus. `log-focus` writes the current focus handle and up to 32 tracked focus scopes with role, accessible label, visibility and bounds to the run log. An empty tracked list does not mean nothing is focused: some elements do not register their focus binding. `wait-for-input-value <accessible name> = <value>` waits for an exact visible accessibility value before a shot. `wait-for-visible` accepts disabled visible controls; `wait-for-button` and `click-button` require an enabled button.

Use `HULL_CAPTURE_EMPTY_HULL=1 HULL_CAPTURE_SWITCHER_INITIAL_ERROR=1` with `switcher-initial-error.scn` at 1280×800 to fail the first project-list page after startup. The scenario checks the switcher-specific Retry and error without activating Retry.

Use `HULL_CAPTURE_EMPTY_HULL=1 HULL_CAPTURE_STARTUP_FAILURE=1` at 760×480 to show a synthetic startup failure notice over the no-route welcome; the notice offers Retry and Dismiss and the capture activates neither.

Use `HULL_CAPTURE_TOOLS_CATALOG_ERROR=1` with `tools-catalog-error.scn` at 760×480 to show the initial built-in Tools catalog error without activating Retry or running a tool. Use `HULL_CAPTURE_TOOLS_CATALOG_ERROR=hold` with `tools-catalog-checking.scn` to hold the scratch retry in Checking; the fixture never runs a tool.

Use `HULL_CAPTURE_INBOX_HISTORY_ERROR=1` with `inbox-compact-history-error.scn` at 760×480 for a synthetic selected-detail history read failure. The scenario selects the seeded question and scrolls without Answer, Retry or Ask Hull again.

Use `1280x1000` for the checked page scenarios below. Each waits for a button specific to the target view before saving its image.

| Target | Scenario | Scratch fixture |
| --- | --- | --- |
| Inbox retained refresh error | `inbox-retained-refresh.scn` | `HULL_CAPTURE_INBOX_REFRESH_FAILURE=1` |
| Inbox next-page error | `inbox-page-failure.scn` | `HULL_AWAY_CAPTURE=long HULL_CAPTURE_INBOX_PAGE_ERROR=1` |
| Inbox next-page Retry | `inbox-page-retry-success.scn` | `HULL_AWAY_CAPTURE=long HULL_CAPTURE_INBOX_PAGE_ERROR=once` |
| Inbox Answered detail read error | `inbox-answered-read-error.scn` | `HULL_CAPTURE_INBOX_ANSWER_ERROR=1` |
| Project Home | `project-home-state.scn` | `HULL_CAPTURE_PROJECT_HOME_FIXTURE=1` |
| Project Home, folder not saved | `project-home-state.scn` | `HULL_CAPTURE_PROJECT_HOME_FIXTURE=1 HULL_CAPTURE_PROJECT_HOME_STATE=missing-without-saved-path` |
| Away briefing | `away-briefing.scn` | `HULL_AWAY_CAPTURE=rows` |
| Away many Updates | `away-many-updates.scn` | `HULL_AWAY_CAPTURE=updates` |
| Away continuation error | `away-page-failure.scn` | `HULL_AWAY_CAPTURE=long HULL_CAPTURE_AWAY_PAGE_ERROR=1` |
| Away continuation Retry | `away-page-retry-success.scn` | `HULL_AWAY_CAPTURE=long HULL_CAPTURE_AWAY_PAGE_ERROR=once` |
| Routine result | Open the single Routine's Result menu | `HULL_CAPTURE_ROUTINE_RESULT=1` |
| Open Work Plan | `work-plan.scn` | `HULL_CAPTURE_WORK_PLAN=working` |
| Voice Cancelling (760×800) | `voice-cancelling.scn` | `HULL_CAPTURE_VOICE_PROGRESS=cancelling` |
| Voice install failure (1280×800) | `voice-install-failed.scn` | `HULL_CAPTURE_VOICE_PROGRESS=failed` |
| Seat draft save failure (760×800) | `draft-save-error.scn` | `HULL_CAPTURE_DRAFT_SAVE_ERROR=1` |
| Markdown preview and project tree | `file-viewer-browser.scn` | `HULL_CAPTURE_VIEWER=1` |

The Away continuation error fixture fails only subsequent page reads in a marked scratch store. Retry remains a real read attempt and fails while the fixture is enabled; it does not establish recovery success.

The draft-save fixture corrupts `preferences.json` only in its fresh scratch data directory. It shows the retained draft and Retry without activating Retry or Send.

`HULL_CAPTURE_PROJECT_HOME_STATE=loading` holds the real Project Home components in loading for the scratch capture, including during project change events; use `project-home-loading.scn`. `error` previews a failure once and leaves Retry on the normal Runtime path. For the compact-rail Work Plan, use `work-plan-narrow.scn` at 760x800 with `HULL_CAPTURE_WORK_PLAN=working`. For rename save failure, use `project-rename-save-error.scn` at 1280x1000 with `HULL_CAPTURE_PROJECT_HOME_FIXTURE=1` and `HULL_CAPTURE_RENAME_FAILURE=1`. The runner installs a trigger scoped to the seeded project's name in the fresh scratch database; it does not establish that Retry succeeds. For Work Plan Loading, use `HULL_CAPTURE_WORK_PLAN=loading` with `work-plan-loading.scn` at 760×800. The offscreen-only fixture holds the first plan read before the tracked operation, only for a marked scratch store; closing the view drops the task. Seed scratch data only through `dev.sh shot`, never the normal Hull data directory.
For a simulated recording in the real New Work composer, use `dev.sh recording <out-dir> <scenario> [light|dark] [WxH]`. It creates and seeds its own scratch directory and opens New Work before playing the scenario. App arguments are rejected. Voice previews never open the microphone. Loading/error previews are initialized once on connected view state; Retry uses the normal Runtime path.

`dev.sh shot` invokes the offscreen renderer, which does not open or move a native window and does not need Accessibility permission. `capture.sh` is its internal worker; use `dev.sh shot` rather than launching the worker directly.

When changing offscreen-capture Rust code or fixtures, compile with `cargo check -p hull-app --features offscreen-capture`; the default app check does not include that code.

For other Away briefing states, `HULL_AWAY_CAPTURE` also accepts `long`, `empty`, `partial`, `loading`, and `failed`. The `updates` fixture adds 30 synthetic completed-work records only to the fresh scratch store; its scenario scrolls to the oldest update without opening any work.

For realistic product captures, set `HULL_CAPTURE_DEMO=1` (a "Shop checkout" project with a Builder conversation and seven questions opened over the last few hours) or `HULL_CAPTURE_DEMO=away` (the same, with the questions arriving during an Away interval so the briefing lists them), and `HULL_CAPTURE_CONFIGURED_MODEL=1` for a ready composer. The captures are for testing the app. The public README and website images come from FigCraft through `demo-assets.sh`, because a capture can contain transparent glass holes (see [Demo loop](../../website/README.md#demo-loop)).

For a populated MCP registry, set `HULL_CAPTURE_MCP_ROWS=1` and use `mcp-managed-rows.scn`. It seeds one disabled synthetic HTTP server in the new scratch data directory; no server is contacted. Set `HULL_CAPTURE_MCP_ROWS=on` instead for an enabled server whose reserved loopback port has no listener. This never contacts an external service and does not establish a successful MCP connection.

For a read-only Work Plan with more steps than fit in the compact panel, set `HULL_CAPTURE_WORK_PLAN=long` and use `work-plan-overflow.scn` at 760×480. It scrolls the first page without loading more steps. This scratch fixture does not hold or demonstrate the transient Loading state. Use `HULL_CAPTURE_WORK_PLAN=continuation-error` with `work-plan-continuation-error.scn` at 760×480 to retain the first page after a failed scroll continuation and restore its Retry notice by closing and reopening the plan. The scene clicks Retry and checks that another failed page leaves the plan open with Retry available. Only continuation reads fail in this marked offscreen fixture.

For a paused Learned main state, set `HULL_CAPTURE_LEARNED_PAUSED=1` and use `learned-paused.scn` at 760×800 or 1280×800. It seeds a synthetic profile and two evidence rows in the private scratch database; it does not call a provider.

For a retained Learned profile after a refresh failure, set `HULL_CAPTURE_LEARNED_REFRESH_FAILURE=1` and use `learned-retained-refresh.scn` at 1280×800. After a successful load of the synthetic profile, the capture substitutes a read error for the next result. The scene dismisses the toast and uses the normal read-only Retry; it does not change the profile or call a provider.

`missing-without-saved-path` supplies a synthetic missing-folder outcome with no roster path. The notice should say “Project folder not saved” with no folder Retry. It does not change or delete the seeded directory or prove a normal Runtime read can produce that outcome.

For a retained completed-results page failure, use `HULL_AWAY_CAPTURE=updates HULL_CAPTURE_COMPLETED_PAGE_ERROR=1` with `completed-results-page-failure.scn` at 1280x1000. The runner corrupts one synthetic result beyond the first page in its new scratch database. The scenario requests the next page and captures Retry without activating Retry or Accept.

For completed-result evidence, set `HULL_CAPTURE_COMPLETED_RESULTS=1` and use `completed-results-evidence.scn` at 1280x1000. It restores scratch Project Home, opens the completed result, expands its conversation evidence and selects an unsupported ZIP. For the Markdown outcome body, use `HULL_CAPTURE_COMPLETED_RESULTS=markdown` and `completed-result-markdown.scn` at 1280x1200. It shows the 256-character outcome preview, then loads the 2,140-character outcome ending `End of the Markdown release review.` without activating Accept or the synthetic link.

For expanded last-recorded queued message activity, set `HULL_CAPTURE_TOOL_ROWS=queued` and use `message-queued-expanded.scn`. The seeded call and result are synthetic transcript data; no message is dispatched. For a successful loaded skill result, use `HULL_CAPTURE_TOOL_ROWS=skill` with `skill-activity-expanded.scn`. It seeds the Runtime result shape, including a synthetic source path; no skill is invoked.

For dictation permission failure, use `HULL_VOICE_CAPTURE=permission-denied` with `voice-permission-denied.scn`. The offscreen fixture injects a synthetic permission error into a marked scratch run and preserves a synthetic draft; it does not access the microphone or ask for OS permissions.

To exercise failed-image Edit without sending a turn, use `HULL_CAPTURE_FAILED_IMAGE=1 HULL_CAPTURE_FAILED_IMAGE_EDIT_SEEDED=1` with `failed-image-seeded-edit.scn`. The fixture writes a synthetic image artifact and failed run in scratch and supplies the corresponding in-memory failed draft; Edit still uses the real recovery action. For a long image name, also set `HULL_CAPTURE_FAILED_IMAGE_LONG_NAME=1` and use `failed-image-long-edit.scn`. It does not call a provider.

For a large plain-text code block, set `HULL_CAPTURE_CODE_BLOCK=large` and use `code-large.scn`. The seeded Rust block contains four visible lines and a long synthetic comment to cross the highlighting limit; no tool or provider runs.

For the transcript Markdown quote, set `HULL_CAPTURE_MARKDOWN_QUOTE=1` and use `workbench.scn` at 1280×1000. The seeded Builder message is local scratch data and contains the reference quote; no provider request is made. Do not combine this selector with another seed fixture.

For duplicate compatible profiles, set `HULL_CAPTURE_CONFIGURED_MODEL=duplicate` and use `model-picker-duplicate.scn` at 760×480. Two keyless scratch routes share one loopback-only catalog and model. The scene selects and reopens a model but never sends a turn.

For selective catalog Retry, set `HULL_CAPTURE_CONFIGURED_MODEL=mixed` and use `model-picker-mixed-refusal.scn` at 760×480. Three keyless loopback routes return a successful catalog, a 403 refusal and a transient 500. The scene retries only the transient route; the runner checks that the success and refusal each received one request and the transient route received two. No model turn is sent.

For a seat model save failure, also set `HULL_CAPTURE_MODEL_SAVE_FAILURE=1` and use `model-picker-save-failure.scn` at 760×480. A scratch-only SQLite trigger rejects Builder's model selection write after seeding an existing choice. The scene selects an alternative and captures the retained choice and recovery notice without activating Retry or sending a turn.

For the built-in Sign in with ChatGPT model catalog, set `HULL_CAPTURE_CONFIGURED_MODEL=siwc-catalog` and use `model-picker-siwc-catalog.scn` at 1280×800. Scratch metadata names a nonexistent session; no token is written. The SIWC adapter returns its built-in incomplete catalog without credential lookup or network access. Do not send a model request or attempt sign-in with this fixture. The notice does not establish a real account's available models.

For the Settings built-in SIWC catalog, additionally set `HULL_CAPTURE_SIWC_SETTINGS=1` and use `providers-siwc-builtin.scn`. This offscreen-only marked-scratch fixture opens the model panel directly for the synthetic route; it does not represent the real saved-connection gate or a working account.

For Skills discovery, set `HULL_CAPTURE_SKILLS_DISCOVERY=1` and use `skills-discover.scn` at 1280×800. It captures the delayed repository list, then waits for Manage repositories. Open Manage to inspect `capture/skills`, choose its Scan action, and close Manage to inspect the retained `available` skill and Retry notice. Retrying reads the same local fixture again; the `broken/SKILL.md` file is deliberately absent. This uses only a marked scratch folder, never the GitHub scan client. The synthetic `available` candidate can open a destination preview; checking it returns a simulated conflict without accessing a network or installing anything.

For an attachment read failure, set `HULL_CAPTURE_ATTACHMENT_READ_ERROR=1` and `HULL_CAPTURE_CONFIGURED_MODEL=ready` with `attachment-read-error.scn` at 760×480. The hidden picker supplies a nonexistent path inside the marked scratch data after preloading `notes.md`; the real read-failure path retains that attachment and an unsent draft. The scene waits for the error, retained chip and draft. No native picker opens and no model turn is sent.


For failed-image Edit, set `HULL_CAPTURE_FAILED_IMAGE=1` with `failed-image-edit.scn` at 760×480. The offscreen-only fixture opens a private scratch Runtime with one scripted unsupported-capability response and preloads a synthetic PNG into Builder’s draft. It does not open a file picker, use credentials or make network requests. The scene sends once, waits for and activates the visible Edit action, then waits for the restored attachment before capturing. Do not combine it with other capture fixtures or app arguments.

For a ready Hull draft, set `HULL_CAPTURE_CONFIGURED_MODEL=ready` with the default successful catalog and use `composer-ready-draft.scn` at 1280×800. The scenario selects the fixture model, types a scratch draft and waits for enabled Send before capturing; it never sends. A successful offscreen run does not establish native focus or a model response.

For the picker with retained models during a later refresh, set `HULL_CAPTURE_CONFIGURED_MODEL=ready HULL_CAPTURE_MODEL_RESPONSE=slow-refresh` and use `model-picker-cached-refresh.scn` at 1280×800. The loopback server answers the first catalog request, then holds later catalog requests; the scene selects a fixture model and reopens the picker without sending a turn.

For a selected missing route without accounts, set `HULL_CAPTURE_UNAVAILABLE_MODEL=1` and use `model-unavailable-missing-route.scn` at 760x480. Only the synthetic Builder seat selects a nonexistent route in the fresh scratch store; the scenario does not open the picker, retry or send.

For a local provider-check failure, set `HULL_CAPTURE_PROVIDER_CHECK_FAILURE=1` and use `provider-check-failure.scn` at 1280×900. The script corrupts only the new scratch provider-routes file; it captures the toast and its in-composer recovery with an unsent draft, without activating Retry or contacting a provider.

For effort-save recovery, set `HULL_CAPTURE_CONFIGURED_MODEL=ready` and use `effort-save-failure.scn` at 1280×800. After the synthetic loopback route loads, the scenario corrupts only the marked scratch provider-routes file, chooses an effort, and dismisses the resulting notice. It does not activate Retry or Send.

For model search, set `HULL_CAPTURE_CONFIGURED_MODEL=ready` and use `providers-catalog-search.scn` at 1280×800: it opens the composer model picker and filters the loopback catalog to `mini` without selecting a model. Set `HULL_CAPTURE_MODEL_RESPONSE=500` and use `providers-catalog-error.scn` for the failure and Retry; the scenario does not activate Retry. Both use only scratch data and the loopback provider.

For a long catalog, set `HULL_CAPTURE_CONFIGURED_MODEL=ready HULL_CAPTURE_MODEL_RESPONSE=large` and use `model-picker-large.scn` at 1280×800: the loopback provider lists 502 models; the scene opens the picker, steps down the list and searches without selecting a model.

For an Inbox read failure, set `HULL_CAPTURE_INBOX_READ_ERROR=1` and use `inbox-read-error.scn` at 760×480. The runner preserves one seeded user-held decision's original route in its scratch data, then substitutes an invalid route shape. The scenario waits for Retry but does not activate it; a successful capture must still be inspected to distinguish the Inbox error from another notice.

For an Answered detail read error, set `HULL_CAPTURE_INBOX_ANSWER_ERROR=1` with `inbox-answered-read-error.scn`. The seed creates one synthetic answered decision through the Store and corrupts its answer record in the private scratch database. The scenario does not submit an answer or activate Retry.

For a durable backup notice alongside a transient provider error, use `toast-backup-catalog-error.scn` at 1280×480 with `HULL_CAPTURE_BACKUP_NOTICE=1`, `HULL_CAPTURE_CONFIGURED_MODEL=ready` and `HULL_CAPTURE_MODEL_RESPONSE=500`. The runner marks only its newly seeded scratch database as an old schema. Inspect both notices and the space between them; the scenario does not activate Retry, Save or Dismiss. A single short notice at this viewport does not by itself exercise shelf overflow.

Set `HULL_CAPTURE_CONFIGURED_MODEL=1` with `dev.sh shot` to give the Hull chat composer a model chip and a Message box instead of the Connect prompt; use `2` for two synthetic keyless routes when checking provider grouping. Seat composers still show "Checking providers...". Use `HULL_CAPTURE_CONFIGURED_MODEL=ready` for a saved OpenAI route, an effort-capable model and a ready catalog: a scratch-only loopback server accepts a fixed dummy key and returns two fixture models; it cannot perform a model turn or contact an external provider. Use the normal Settings or model-picker scenarios with this fixture. With `ready`, set `HULL_CAPTURE_MODEL_RESPONSE` to `500`, `401`, `malformed`, or `slow` to make `/v1/models` return that HTTP error, invalid JSON, or a 30-second delayed success; the default is `success`. The fixture prints its ephemeral loopback endpoint and dummy key to stderr for add-provider scenarios. It never contacts a real provider. For the discovery failure with Retry, use `HULL_CAPTURE_CONFIGURED_MODEL=discovery-error` with `model-picker-discovery-error.scn` at 760x480. The scratch provider points to a reserved, non-listening loopback port; no provider credentials or external server are used.

For Find reaching an earlier saved run, set `HULL_CAPTURE_OLDER_RUNS=1` and use `find-older.scn` at 1280x1000. It seeds three earlier completed runs, the oldest holding `saffron-lantern-42`, and searches for that phrase with ⌘F.

For one 1,500-message run spanning many saved pages, set `HULL_CAPTURE_LONG_RUN=1` (the first message holds `saffron-lantern-42`). The scratch store is for measuring resident rows and memory while scrolling a single long run.
