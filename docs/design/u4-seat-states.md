# U4 all-seat list and detail states

Owner: design.designer. Date: 2026-10-23. Builder: ui.impl, slice 04 plan row U4 (`seats.rs`, `projections.rs`, shell wiring). Grade: native, Pass, Fail or Not graded per row of section 9.

Authority:
- The [slice 04 plan](../../missions/hull-v1/slices/04-ui-and-seat-view/PLAN.md) (Read path, lines 72 to 74 on main 1234401, and row U4 at line 117) owns behavior. [GOAL](../../GOAL.md) is product authority.
- The [workbench brief](slice-04-workbench.md) (U2a) sections 4 to 6 and polish waves [2](polish-wave2-status.md) and [4](polish-wave4-roster.md) are the visual authority. This note says what each field of `SeatView` shows and in which words. It adds one layout value (section 7) and one row word (section 2).
- The data shapes are `hull_core::seat_view` on main 1234401: `SeatView`, `SeatAttention`, `SeatLifecycleState`, `SeatUsage`, `SeatDeliveryControl` and `ViewAvailability`.

## 1. The rule

**The screen never says more than the snapshot knows.** Each `ViewAvailability` field that is not `Available` gets words, never a blank, a zero or a guess:

| Value | Words |
| --- | --- |
| `Unavailable` | "not available" |
| `Unsupported` | "not supported for this seat" |
| `Unknown` | "unknown" |

The independent axes (lifecycle, attention, run, task, delivery policy, effective guard, execution, quiescence, held count) stay separate fields. The row shows one primary signal (brief 4). The detail shows every axis on its own line (section 4). No badge combines two axes.

## 2. Roster row: which status

The row's status comes from `attention` first, then from the run and lifecycle. First match wins:

| Snapshot | Row status | Mark (wave 2) | Right slot (wave 4) |
| --- | --- | --- | --- |
| Human control acknowledged for this seat (the app's control command result, brief 5.4). `SeatView` carries no control owner, so the row never infers You from `delivery` | You | you | "You" |
| `NeedsAttention { Failed }` | Failed | failed | "Failed" |
| `NeedsAttention { Waiting }` or `{ Blocked }` | Waiting | waiting | "Waiting" |
| `NeedsAttention { Stale }`, or the whole snapshot is stale or disconnected | Stale | stale | "Stale" |
| `attention: None` and `current_run: Available(Some)` | Running | running, held back | held count or age |
| `attention: None`, no run, no task, lifecycle `Awake`, `IdlePending` or `Dormant` | Idle | idle | held count or age |
| anything else (`attention: Unknown`, or a run, task or lifecycle that is not `Available`) | **Unknown** | idle shape, `text_faint` | **"Unknown"** |

Unknown is the one new row word. Main 1234401 draws Unknown as a silent idle mark, which tells the user the seat is idle when Hull does not know that. Unknown gets its word in the right slot, like the attention states, and C10 and C12 add it to their label list. Its tooltip and accessibility label say why: "{name}, status unknown: {first unavailable field} {words from section 1}". REVISIT if the store can rule out Unknown for every live seat.

Unchanged from wave 4: one right item, the held count ("⏸ 2 held") before the age, the age from `last_activity` ("now", "2m", "1d", "Never", and "?" for `Unknown`), and the full timestamp in the tooltip.

## 3. Groups and order

- Group by `pod`. `Available(Some(pod))` uses the pod's display name. Seats with `Available(None)` go in "Ungrouped", last. Seats whose pod is not `Available` go in "Pod unknown", after Ungrouped. Grouping never hides a seat (PLAN line 72).
- Main 1234401 labels pods "Pod 1", "Pod 2" because the snapshot carries only a `PodId`. That is a placeholder, and the Pod N labels stay Not graded until the snapshot carries a pod name. Do not invent names from seat names.
- Order inside a group: by display name, then seat ID. A status change never reorders rows. Attention is found by the mark and the word, not by position.
- Selection is the seat ID. It survives reorder, rename and resnapshot. Rows never move under a pressed pointer (brief 4).

## 4. Seat detail

### 4.1 Header (brief 5.1)

```text
impl  · core · claude-sonnet-4.5                    [◐ Waiting]  ≈ $0.42 est.  [Take control]
Working on: Fix the reaper drain · updated 3s ago
```

- Line 1: name in `type_title`, then " · {pod} · {model}" in `type_meta` `text_muted`. Model is `route_label`: `Available(Some(label))` shows the label, `Available(None)` shows "no model set", anything else shows "model {section 1 words}".
- Right: the status pill (wave 3), the cost (4.3), the Control button (brief 5.4).
- Line 2, `type_meta` `text_muted`, drawn only when it has content:
  - "Working on: {task title}" when `current_task` is `Available(Some)`. The title is a link to the task once slice 05 W5a lands, plain text before that. No task draws nothing here. It is never "No task" in the header.
  - "updated {age} ago" from the snapshot's `observed_at`, shown only when it is older than 10 s or the seat is Stale. Fresh data shows no freshness line.
  - "Dormant · viewing doesn't wake it" for a dormant seat.
  - "Restarted {age} ago" when `generation` changed since this window last saw the seat.

### 4.2 State popover (brief 5.2)

Opened from the status pill by click, Return or Space. `raised`, radius 6, 12 pt inset, 320 pt wide (section 7), anchored under the pill, Escape closes it and returns focus to the pill. One line per axis, label in `type_label` `text_muted`, value in `type_meta` `text`:

| Label | Value words |
| --- | --- |
| Lifecycle | Awake, Going idle (`IdlePending`), Dormant |
| Attention | Nothing needs you, Waiting for input, Blocked, Failed, Stale, unknown |
| Run | "Running" when `current_run` is `Available(Some)`, "No run" for `Available(None)` |
| Task | the task title, or "No task" |
| Delivery | Automatic, Paused (desired policy) |
| Automatic messages | Go through (`Open`), Held (`Protected`), Holding… (`Pending`), "Can't hold: {reason}" (`Blocked`), unknown, not supported |
| Execution | Idle, Active, Stopping, unknown, not supported |
| Safe point | Reached (`Quiescent`), Waiting for a safe point (`Pending`), "Can't reach one: {reason}" (`Blocked`), unknown, not supported |
| Held messages | "{n} held", "None held" for 0 |
| Occupant | "Occupant {generation}" or "No occupant" |
| Last active | full local time, or "Never active" |
| Updated | full local time of `observed_at` |
| Usage | see 4.3 |

Any field not `Available` uses section 1's words. `reason` words, from `SeatControlReason`:

| Reason | Words |
| --- | --- |
| `DeliveryInFlight` | a message is being delivered |
| `ExecutionInFlight` | the seat is mid-run |
| `UncancellableOperation` | a step that can't be stopped is running |
| `StaleGeneration` | the seat was restarted |
| `StoreUnavailable` | Hull's store isn't reachable |
| `UnsupportedOperation` | this seat doesn't support it |

The popover is read only. It never has a button that changes state. Those live in the control bar (brief 5.4).

### 4.3 Cost and usage

From `usage: ViewAvailability<SeatUsage>`. Header shows cost only. The popover's Usage line shows cost and tokens.

| Snapshot | Header and popover cost |
| --- | --- |
| `status: ProviderReported`, `cost_coverage: Complete`, one currency | "$0.42" |
| `status: Estimated`, coverage Complete | "≈ $0.42 est." |
| `cost_coverage: Partial` | "at least $0.42" with tooltip "Some runs have no price" |
| several currencies | "$0.42 + €0.10", same rules per amount |
| no amounts, `cost_coverage: Unknown`, `status: Unknown`, or `usage` not `Available` | "cost unavailable" |

Never "$0.00" unless the store reports a complete zero. Amounts round to 2 decimals, below $0.01 shows "< $0.01". Tokens in the popover: "12.4k tokens", "at least 12.4k tokens" when partial, "tokens unavailable" when unknown. The row shows no cost (brief 4).

## 5. Freshness, refresh and project switch

| Event | What the user sees |
| --- | --- |
| Snapshot loading | brief 6: nothing for 150 ms, then 3 skeleton rows |
| Event applied | the row updates in place. No flash, no animation, selection kept |
| Cursor gap, lag or missing history (resnapshot) | the current list stays on screen. After 150 ms a `type_meta` `text_muted` line "Refreshing seats…" shows above the roster until the new snapshot paints. Then the list updates in place by seat ID |
| Runtime disconnected | brief 6 banner, every row Stale, control actions disabled with the reason in their tooltip |
| Seat removed while selected | the detail shows "{name} was removed from {project}." in `type_body`, the last known header greyed in `text_muted`, and no controls. The roster has no selection. Up or Down selects the nearest row |
| Seat added | it appears in its sorted place. Selection and scroll offset don't move |
| Project switch | the roster and detail clear at once. Nothing from the old project paints after the switch (selection epoch). Selection restores the last selected seat for that project if it still exists, otherwise none |
| Dormant seat opened | the recorded transcript shows. Nothing wakes the seat. The header line says so (4.1) |

## 6. Empty project states

Brief 6 is unchanged. One addition: a project whose seats are all Dormant is not empty. It shows the full roster, every row Idle with its age.

## 7. Layout value

| Value | Use |
| --- | --- |
| 320 pt | State popover width |

Everything else comes from U2a, wave 2 and wave 4.

## 8. Accessibility

- Row label (brief 4): "{name}, {status}, {secondary}, last active {age}". Unknown adds "because {field} is {words}".
- Header reads: name, pod, model, status, cost, then the "Working on" line.
- The popover is a list. VoiceOver reads "{label}, {value}" per line in table order.
- Freshness: "Refreshing seats" and "{name} was removed" are announced once, politely. Event updates to a visible row are not announced.

## 9. Acceptance (native, graded on the U4 PR)

Capture head and its main base with `docs/scripts/ui-capture`, light and dark, 1280 x 800 and 760 x 480, 2 runs with identical hashes, scratch `--data-dir` only. A grade covers only the captured tree. Rows that need live events or VoiceOver are graded on a recorded run or marked Not graded.

| # | Check | Pass when |
| --- | --- | --- |
| U4-1 | Every seat shown | a project with awake, dormant, failed, ungrouped and no-mission seats lists all of them. None is filtered by pod or mission |
| U4-2 | Status mapping | each row in the section 2 table appears with its mark and right-slot word, including Unknown |
| U4-3 | No silent idle | a seat with `attention: Unknown` or an unavailable run or lifecycle shows "Unknown", never the Idle look alone |
| U4-4 | Axes separate | the popover shows every section 4.2 line with its own value. A seat that is Running with delivery Paused and 2 held shows all three, and the row shows one mark |
| U4-5 | Unavailable words | each section 1 value appears on some fixture field with its words. No blank, no 0, no "$0.00" for unknown |
| U4-6 | Cost | each section 4.3 row renders its exact text |
| U4-7 | Task and freshness | "Working on" shows only with a task. "updated {age} ago" shows only past 10 s or when Stale |
| U4-8 | Selection survives | reorder, rename, resnapshot and seat add keep the selected seat. Removal shows the 5 notice |
| U4-9 | Project switch | after a switch nothing from the old project paints, recorded during streaming |
| U4-10 | No wake | opening a dormant seat's detail and popover leaves it Dormant in the store (store readback before and after) |
| U4-11 | Refresh line | a forced cursor gap shows "Refreshing seats…" only after 150 ms and keeps rows on screen |
| U4-12 | Pod labels | real pod names show when the snapshot carries them. "Pod N" placeholders are Not graded |
| U4-13 | Popover keys | Return or Space opens it, Escape closes it, focus returns to the pill, focus ring visible |
| U4-14 | Brief rows | C1 to C14 hold on the roster, header and popover. C10 and C12 include Unknown |
| U4-15 | Copy | the words in this note only, sentence case, no em dashes |

Fixture set ui.impl adds so each row can be captured: one seat per section 2 row, every section 1 value on at least one field, every 4.3 cost row, a task and no task, a stale snapshot, a removed selected seat and a 100-seat project.

## 10. Reference board

Mobbin `search_screens` (platform web, query "AI agent sessions list with status") on 2026-10-23, inspected at full resolution. Cited by URL only, not redistributed.

| Use | Reference | What to take | What not to take |
| --- | --- | --- | --- |
| Sidebar list of agent sessions with a status word | [Devin home](https://mobbin.com/screens/92e0222c-8ba8-4abe-bc18-3ddef5b2e357). A sidebar "Recent" list, each session a truncated title over a small status line ("PR is ready", or an age) with a dot for unread. | A status said in words beside the name, truncation on the title, the age as the quiet fallback. | The second line on every row (Hull rows are one line, wave 4) and the blue unread dot as the only signal. |
| Status as a word, missing values shown | [Browserbase sessions](https://mobbin.com/screens/83f59ea7-5d42-4f61-8c46-59b76da11fc1). A session table with a "Completed" status word, start time, duration, region, expiry and a Metadata column that shows a dash when empty. | Status said in words, an empty field drawn as an explicit mark rather than left blank. Hull goes further and says why (section 1). | The dash itself (it says nothing about why) and the dense column table. |

Rejected after inspection: [Snowflake agent configuration](https://mobbin.com/screens/f0e79a9d-e640-488e-b31c-ec1e6d2e2750) (same agent query). It is a settings form, not a list of running agents.

Gap: no inspected screen shows separate delivery, execution and safe-point axes for one agent, or a cost that is honestly partial. Sections 4.2 and 4.3 are Hull's own design from the slice 04 plan read path and the `seat_view` types.

Unverified: no U4 UI exists. This note is checked against the plan, `hull_core::seat_view` and the app on main 1234401 only.
