# Slice 07 autonomy design brief (A4)

Owner: design.designer. Date: 2026-10-22. Status: draft IA and states to inform A0. Finish before A5. Plan item: `07-autonomy/A4`.

Authority:
- The [slice 07 plan](../../missions/hull-v1/slices/07-autonomy/PLAN.md) owns scope and behavior. [GOAL](../../GOAL.md) is product authority.
- The accepted [slice 04 workbench brief](slice-04-workbench.md) (U2a) is the visual authority, with the [slice 06 brief](slice-06-user-model.md) (M4) for confidence words and the Answered for you view.
- This brief adds no new tokens, sizes or colors. It adds three Lucide icons to the U2a 3.4 table: `moon` (away), `lock` (always asks you) and `external-link` (open record), each checked to exist at tag 1.61.0 on 2026-10-22.
- Behavior names below (interval, policy revision, cursor) are the plan's conceptual records. A0 freezes the real names. Nothing here claims an API exists.

## 1. Design read

Away is a presence switch, not a permission screen. The user should be able to answer three questions without reading a manual:

1. Am I away right now, and how do I come back?
2. What will Hull never do without me, even while I'm away?
3. When I'm back, what happened, what was decided for me and why, and what still waits?

The briefing is a factual ledger built from the event log. It is not a chat summary. Every line links to the record it came from. Hull never sounds more finished than the records are: "attempted" is not "done", "answer recorded" is not "delivered", and an unknown cost is not zero.

## 2. Where it lives

No new top-level destination.

| Entry | What it does |
| --- | --- |
| Sidebar footer row "Go away" (28 px, pinned to the bottom of the sidebar) | Opens the away popover (section 3). In the 48 px rail it is a `moon` icon button in the same position, with the name in its tooltip and accessibility label |
| Cmd-K "Go away…" / "I'm back" | Same as the footer row. Only one of the two is listed, matching the current state |
| ⌘⇧A | Opens the away popover from anywhere. Proposed, not yet in any keymap. A5 checks for collisions with the shipped keymap before adopting it |
| Cmd-K "Last away briefing" | Reopens the most recent briefing (section 5), read state kept |
| Inbox header line "While you were away: {n} to review" | Opens the briefing. Shown until the briefing is marked reviewed |

The footer row is the one place the state lives. Slack puts its pause control and its "paused until" state in the same menu ([Slack pause notifications](https://mobbin.com/screens/3d490c9c-2ff9-4fa4-8a9f-09d5bc78b7ea)), and Hull follows that: you leave and come back from the same spot.

## 3. Going away

The popover is `raised`, radius 10, 320 px wide, anchored to the footer row. Contents, top to bottom:

- **Title**: "Go away" in `type_body_strong`.
- **What changes**, one line in `type_body`. The copy depends on M4's "Let the lead answer for me" control:
  - On: "While you're away, within tested topics, the lead may answer for you and log it for review." This reuses M4's control wording exactly.
  - Off: "Let the lead answer for me is off, so questions wait for you. Work that doesn't need you keeps going." Plus a text button "Open controls" that opens the M4 Controls segment.
- **Always asks you**, a `type_label` header and the never-list (section 4) with a `lock` icon per row. Read-only here.
- **Awake-only notice**, `type_meta` `text_muted`: "Hull works only while this Mac is awake and Hull is open." (ADR 0002. Away is not a background service.)
- **Buttons**: Cancel and Go away (primary, default). Return confirms. Escape cancels and returns focus to where it was.

There is no expiry picker. The domain model sets no mandatory expiry. Slack's "Remove status after" ([Slack set a status](https://mobbin.com/screens/174ec472-ef7a-427c-969a-d6ba5bb55e18)) is the pattern to reuse if optional user-selected expiry is ever accepted. Until then, adding it is out of scope.

### 3.1 While away

- **Footer row** shows the `moon` icon, "Away since {time}" in `type_body`, on `selected` fill. It is not a status color: away is a presence, and amber, green, red and violet already mean seat states in U2a. In the rail the `moon` icon sits on `selected` fill. Grayscale and thumbnail screenshots must still show it (A4-3).
- **Popover while away**: title "You're away", "Since {time} · {n} answered for you · {m} waiting on you", the never-list collapsed to one line "Always asks you: 4 kinds of action" (expandable), and a single primary button "I'm back". Return confirms.
- **Inbox**: held never-list items stay in Waiting on you like any other request, with one extra `type_meta` line: `lock` icon and "Held for you: {kind}" (for example "Held for you: sends to a client"). No other row changes.
- **Restart while away**: Hull reopens in the away state. The footer row reads "Away since {time}", and if Hull was not running for part of the interval the briefing says so (section 5.3).

## 4. Never-list

Five rows, always shown in this order and these words. They are the five items of the M4 hard-boundary abstention ("Hull always asks you about this", slice 06 brief section 4), in the same order. M4's "access and credential changes" is one row here, as in M4.

| Kind | Row text |
| --- | --- |
| Spending | Spending money |
| Client-facing | Sending anything to a client or publishing |
| Irreversible | Anything that can't be undone |
| Access | Changing access or credentials |
| Configured | Anything you've told Hull to always ask about |

- The list also appears read-only in the M4 Controls segment under "Always asks you", below the three M4 switches, so it is findable when not going away.
- Rows have no switches. A hard limit is not a preference. The line under the list reads "These always wait for you, away or not."
- Tools Hull can't classify are held too. They are not a fifth row. The held inbox item says "Held for you: Hull can't tell what this tool will do."

## 5. Return briefing

### 5.1 Opening

Choosing "I'm back" closes the interval and opens the briefing as a sheet, built like the M4 model sheet: `raised`, radius 10, floating shadow, filling the main region with 32 px margins and keeping the sidebar visible. Escape closes it and focus returns to the footer row. The briefing is not opened by anything other than the user's own return or an explicit entry from section 2.

### 5.2 Layout

```text
While you were away                                        [Done reviewing ⌘↵]
Tue 14:02 to 18:30 · 4 h 28 m · 2 projects
3 waiting on you · 5 answered for you · 7 done · 2 not finished · Cost $1.84 + 1 unknown

Summary (written by {model}. The list below is the record.)
  Two short sentences, or "Couldn't write a summary. The full list is below."

Waiting on you (3)                                   Hull  ·  Acme site
  Approve $40 domain renewal         lock Held for you: spending money   impl · 16:12  [Open]
  ...
Answered for you (5)
  Use Postgres 16 for staging?  → "Yes"   Likely what you'd choose   lead · 15:03
     Why this answer · Record ↗                        ○ Not reviewed  [Mark reviewed] [Correct]
Not finished (2)
  Deploy preview  Attempted · result unknown          qa · 17:40   Record ↗
Done (7)
  ...
Hull was not running from 16:40 to 17:05.
```

- **Order** is fixed: Waiting on you, Answered for you, Not finished, Done. Things that need the user come first. Empty sections are left out, not shown as "0".
- **Header**: "While you were away" in `type_title`. The interval line and the count line in `type_meta` `text_muted`. Counts are text, never colored chips.
- **Projects**: with more than one project, each section groups rows under `type_label` project headers. Only authorized projects appear.
- **Rows** follow the Linear inbox anatomy ([Linear inbox](https://mobbin.com/screens/beb9d6b3-ec34-46d7-9332-320fcb32a338)): title in `type_body`, a context line in `type_meta` `text_muted`, the seat and time right-aligned in `text_faint`. A right-column kind label in words follows [Sketch updates](https://mobbin.com/screens/e3528404-755d-4fb2-a629-edb1fedaefaa) ("Attempted", "Held for you", "Answered").
- **Record ↗** (`external-link` icon) opens the exact task, decision, event or transcript the row came from. If it is gone or redacted, the link is replaced by "Record unavailable" in `text_faint`, and the row stays.
- **Answered for you rows** reuse M4 section 7 exactly: the confidence words, Why this answer, the hollow-circle "Not reviewed", Mark reviewed and Correct. Their delivery state is a second meta line: "Answer recorded · not delivered yet", "Delivered" or "Held: you had control of this seat".
- **Cost**: the sum of recorded costs plus "+ {n} unknown" when any run has no cost. Never "$0.00" for an unknown cost.
- **Summary**: optional. Shown only if a summary exists, labeled with the model that wrote it and the words "the list below is the record". `type_body` `text_muted`, at most 3 lines. If generation fails or is off, the line above the list says so and nothing else changes.

### 5.3 States

| State | Treatment |
| --- | --- |
| Nothing happened | "Nothing happened while you were away." in `type_body`, the interval line above it, Done reviewing still available. Confluence's quiet end state is the reference ([Confluence for you](https://mobbin.com/screens/074d1008-22d5-4aee-a263-bc15b5a3492d)), without the illustration |
| Loading | Rows show nothing for 150 ms, then 3 skeleton bars per section (U2a loading rule). The header and counts appear only when the first page is committed |
| Long interval | Sections page at 50 rows with "Show {n} more" at the end of each. Counts in the header are totals, not page counts |
| Hull not running | An inline row in time order, `type_meta` `text_muted`: "Hull was not running from {t1} to {t2}." Also "This Mac was asleep" when that is what the record says. If Hull reopened after the away period ended, the row reads "Hull was not running from {t1}. It reopened at {t2}." so nothing between those times is implied to have happened |
| Answer raced the return | "Was being answered when you came back. Now waiting on you." in Waiting on you, not in Answered |
| Policy or request changed | "Not answered: the question changed while you were away." in Waiting on you |
| Failed or uncertain | Not finished, kind label "Failed" with `circle-alert` in `status_error`, or "Attempted · result unknown" in `text_muted`. Never retried by viewing |
| Summary failed | "Couldn't write a summary. The full list is below." |
| Load error | `status_error` glyph, "Couldn't load the briefing", reason in `text_muted`, Retry. The away interval is already closed, and retrying never reopens it |
| New activity after return | A divider at the end: "{n} new since you came back" with Open inbox. They never merge into the reviewed interval |
| Reviewed | Header line gets "Reviewed {time}". Reopening shows the same content. The inbox header line goes away |

### 5.4 Done reviewing

Done reviewing (⌘↵) marks the briefing read and closes it. The text next to it reads "This marks it read. It doesn't approve or accept anything." Unreviewed answered-for-you entries stay unreviewed in M4's Answered for you filter. Viewing or reviewing never answers, wakes a seat or deletes anything.

## 6. Keyboard and VoiceOver

- **Popover**: Tab order follows reading order. Return runs the primary button. Escape closes.
- **Briefing**: ↑↓ move between rows across sections. Return opens the row's record. Space expands Why this answer. M marks the focused answered row reviewed. C opens Correct. ⌘↵ is Done reviewing. Escape closes. Focus is visible throughout (C4).
- **VoiceOver**: the footer row reads "Away since {time}, button" or "Go away, button". Toggling announces "You're away" or "You're back. Briefing open." Each briefing row reads "{section}, {title}, {kind}, {seat}, {time}". Section headers are headings, so rotor navigation works.

## 7. Reference board

Every Mobbin screen below came back from `search_screens` (platform web) on 2026-10-22 and was viewed at full resolution by design.designer on that date. A5 reinspects each one (PLAN A4 row) and records the checker.

| Use | Reference | What to take | What not to take |
| --- | --- | --- | --- |
| Explicit presence with its own exit | [Slack pause notifications](https://mobbin.com/screens/3d490c9c-2ff9-4fa4-8a9f-09d5bc78b7ea). Query: "do not disturb mode active banner with turn off button". The user menu row reads "Pause notifications On", and its submenu says "Notifications paused until 9:14 PM" with "Resume notifications" first | The active state stated in words where it was turned on, with the way back as the first action | The schedule and timed pause. Hull has no expiry |
| Status set by an explicit choice | [Slack set a status](https://mobbin.com/screens/174ec472-ef7a-427c-969a-d6ba5bb55e18). Query: "Slack set status dialog with clear after duration". A small dialog with the status text and a "Remove status after" menu | A small, single-purpose dialog with one clear commit | The expiry menu, unless optional expiry is accepted later |
| Briefing row anatomy | [Linear inbox](https://mobbin.com/screens/beb9d6b3-ec34-46d7-9332-320fcb32a338) and [Linear inbox empty detail](https://mobbin.com/screens/18c6955a-c42f-4cc1-9aa2-0276456720fb). Query: "Linear inbox notification list grouped by issue". Rows with a title, a reason line ("Project update reminder", "Overdue") and a right-aligned age, and an unread count | Title plus one reason line plus age, and a total count | Per-row avatars and colored project icons |
| Kind label in words | [Sketch updates](https://mobbin.com/screens/e3528404-755d-4fb2-a629-edb1fedaefaa). Query: "catch up summary of activity while you were away". Rows with a path context line, a word kind label (Mention, Star, Asset) and an age column | A text column naming what kind of event each row is | Unread/Read tabs. A briefing has one read state |
| Quiet end of activity | [Confluence for you](https://mobbin.com/screens/074d1008-22d5-4aee-a263-bc15b5a3492d). Same query. "Pick up where you left off" above a feed that ends in "No more activity" | A plain end-of-list line | The illustration and feed tuning |
| Rejected: one row per event | [TheyDo updates](https://mobbin.com/screens/f6382495-3337-4aae-af89-38063f4d28b5). Same query. Every edit by one person is its own row ("Created a data point for a metric" seven times) | Nothing. It shows why Hull groups by outcome instead of listing raw events | All of it |

Gap: no inspected screen shows decisions made on the user's behalf with reasons, or a list of actions that always wait. Sections 4 and 5.2 are Hull's own design, and A6's native walkthrough proves them, not a reference.

## 8. Acceptance checklist (A4, graded during A5 and A6)

These apply U2a C1 to C14 to the slice 07 surfaces, plus the checks below. A failing row is a finding in the slice `proof/visual-review.md`.

| # | Check | Pass rule |
| --- | --- | --- |
| A4-1 | Tokens | Every value maps to a U2a token. Only `moon`, `lock` and `external-link` are new icon uses (C3). |
| A4-2 | Contrast and themes | C1, C2, C7, C8 hold on the popover, footer row, rail button, held inbox line and briefing, in both themes. |
| A4-3 | Away is unmistakable, not a status | The away footer row or rail button is identifiable in a grayscale screenshot and at 25% scale. It uses no `status_*` color. |
| A4-4 | Never-list visible | The five rows in section 4 are visible in the go-away popover and in Controls, in the words given, with no switches. |
| A4-5 | Keyboard | Go away and come back by keyboard only (⌘⇧A or Cmd-K, Return). Briefing fully usable with ↑↓, Return, Space, M, C, ⌘↵, Escape, focus visible (C4). Escape returns focus to the origin. |
| A4-6 | VoiceOver | Section 6 labels and announcements, headings for sections, reading order equals visual order. |
| A4-7 | Truth in copy | No briefing line says "done" for attempted work, "delivered" for a recorded answer, or "$0" for unknown cost. Checked against the event fixture used by A6. |
| A4-8 | Minimum size | At 760 x 480 the rail shows the away button, the popover fits, and the briefing scrolls with its header and Done reviewing visible (C5, C6). |
| A4-9 | Reduce Motion | Popover and sheet appear without animation (C9). |
| A4-10 | Copy | Section words only, sentence case, no em dashes (C13). "Approved" as a past-tense outcome never appears in the briefing. Action labels such as "Approve $40 domain renewal" in Waiting on you are allowed. |
| A4-11 | States | Every row in 5.3 plus present, away, away with answering off, held item in inbox, restart while away, and reviewed briefing is screenshotted on fixture data in both themes. |
| A4-12 | Privacy | Redacted or unavailable records show "Record unavailable", never partial content. No screenshot shows tool arguments or secrets. |

Unverified: no slice 07 UI exists. This brief is checked against the plan, U2a and M4 only. Native screenshots, VoiceOver runs and the event-fixture comparison happen in A5 and A6.
