# Slice 06 user-model design brief (M4)

Owner: design.designer. Date: 2026-10-21, refreshed 2026-10-23 against the slice 05 W4 brief. Status: designer-finalized M4 brief, proposed for lead acceptance before M5. The architect's requirements draft (PR #50) is carried into this brief in full.

Authority:
- The [slice 06 plan](../../missions/hull-v1/slices/06-user-model/PLAN.md) owns scope and behavior. [GOAL](../../GOAL.md) is product authority.
- [PRODUCT.md](../../PRODUCT.md), the accepted [slice 04 workbench brief](slice-04-workbench.md) (U2a), the [palette brief](slice-04-palette.md) and the [slice 05 workflows brief](slice-05-workflows.md) (W4) are the visual authority. Inbox layout, rows, the decision detail, answer states and Back come from W4. This brief only adds to them.
- This brief adds no new tokens, sizes or colors. Every visual value below is a U2a token name or a W4 layout value.
- Native visual review goes in the slice `proof/visual-review.md`.

## 1. Design read

The model is a quiet, inspectable ledger. It is not a persona and it is not a quiz. The user should be able to answer four questions quickly:

1. What does Hull think I prefer?
2. Why does it think that?
3. Where did that come from?
4. How do I fix or remove it?

Hull should never look more certain than its evaluation allows. Hull's tone stays plain throughout: "When X, you usually choose Y", not "You are".

## 2. Where it lives

No new top-level destination. There are three entry points:

| Entry | Opens |
| --- | --- |
| Palette action "What Hull understands" | Model view as a sheet over the current window, built like the palette: `raised`, radius 10, floating shadow. It fills the main region with 32 px margins (U2a spacing) and keeps the sidebar visible |
| "Why this answer" in the W4 decision detail suggestion block, or on an Answered for you entry | Same sheet, filtered to the beliefs and sources used by that proposal |
| Palette action "Import material for Hull…" | Import sheet (section 5) |

Inside the model sheet there are three segments: Beliefs, Sources and Controls. Cmd-1, Cmd-2 and Cmd-3 switch between them while the sheet has focus. That takes precedence over the Transcript and Terminal keys and the W4 Work tab keys underneath. Escape closes the sheet and returns focus to where the user was. Below a 720 pt main region (W4 section 5) the sheet fills the main region with 12 pt margins.

### 2.1 Palette actions

These follow palette brief 7.1 and 7.1a. No new shortcuts.

| ID | Label | Group | Binding | Unavailable when |
| --- | --- | --- | --- | --- |
| `model.open` | What Hull understands | Go to | none | never |
| `model.import` | Import material for Hull… | Go to | none | never |
| `decision.why` | Why this answer | Inbox | none | "No suggestion yet" |
| `settings.learning.toggle` | Learn from my answers | Settings | none | never. Context "Settings, now On" or "now Off" |
| `settings.use_model.toggle` | Use Hull's understanding | Settings | none | never. Context as above |
| `settings.self_answer.toggle` | Let the lead answer for me | Settings | none | "Needs Use Hull's understanding", "Not available yet: Hull hasn't been tested enough" |

The Settings rows change the same state as the Controls segment (section 6). Turning a control on from the palette is allowed. The palette never turns on Let the lead answer for me when the Controls segment would show it disabled.

## 3. Belief rows

```text
When a change touches billing, prefer asking first.                 You said this
  Because: 4 of your answers in Sept chose "ask" for billing work.  4 sources · All projects · Changed 2d ago
                                                         [Correct]  [Remove]   (shown on hover/focus, always in a11y)
```

- **Statement**: `type_body` in `text`. Always conditional ("When X, prefer Y"), never a trait ("You are cautious").
- **Origin label**: right-aligned, `type_meta`. It takes one of two values:
  - "You said this" for direct user corrections and explicit edits
  - "Hull inferred this" for everything else

  The label is text, not color. The statement itself has no prefix, so the fact is stated once, by the label.
- **Reason line**: `type_meta` `text_muted`. At most 2 lines, then truncated with "Show more". It must cite concrete choices, never a score.
- **Meta line**: source count, visibility scope ("All projects", "Hull project only") and last change. All `type_meta` `text_faint`.
- **Actions**: Correct and Remove, as compact 24 px buttons. They are visible on hover or focus and always reachable by keyboard and VoiceOver.
- **Correct** opens an inline editor with the statement prefilled. Saving creates a "You said this" revision. The old belief shows as "Replaced by your correction" in history, so history is never rewritten.
- **Row height** varies. Lists are virtualized, and the selection follows the belief ID.
- **Sort**: by most recently changed. A filter row offers All, You said this, Hull inferred this and Needs attention.

## 4. Confidence and abstention vocabulary

There is one vocabulary, used in proposals, Why this answer, Answered for you and accessibility labels. M0 maps the evaluated bands to these words. This brief owns only the words. No percentages and no score bars.

| State | Words shown | When |
| --- | --- | --- |
| High | "Likely what you'd choose" | Evaluated band high, inside the evaluated scope |
| Medium | "Might be what you'd choose" | Evaluated band medium |
| Low | "Not sure" | Evaluated band low |
| Abstain: no evaluation | "Hull hasn't been tested on questions like this" | No evaluated band for this context |
| Abstain: not enough evidence | "Not enough to go on" | Insufficient evidence |
| Abstain: conflicting | "Your past choices disagree here" | Conflicting evidence. Show both sides in Why this answer |
| Abstain: hard boundary | "Hull always asks you about this" | Money, client sends, irreversible, access and credential changes, configured boundaries |
| Abstain: stale | "Out of date, refreshing" | Model, source, policy or request changed |
| Abstain: model off | "Suggestions are off" | Use Hull's understanding is off. No suggestions and no answering for you |
| Answer-for-you off | Nothing extra. Suggestions show with their normal confidence words, and the lead never answers for you | Let the lead answer for me is off while Use Hull's understanding is on. Manual suggestions stay available (section 6) |
| Provider failure | "Couldn't get a suggestion. Answer as usual." | The provider call failed or timed out. Retry is a quiet text button, never automatic in a loop |

Rules:
- The confidence words sit in `type_meta` `text_muted` before the proposal's reason, never as a colored badge. Status colors are not used for confidence, because confidence is not a status.
- Abstention never blocks manual answering. The answer field and options stay fully usable.
- No proposal at all reads "No suggestion yet", the same words slice 05 uses.
- The typed state `Unevaluated` (architecture `ConfidenceAssessment`, D8 "Manual suggestions say Unevaluated") is shown with the Abstain: no evaluation words. "Unevaluated" is the record name, never screen copy.

### 4.1 Where it sits in the W4 decision detail

Slice 06 changes only the Suggestion block of W4 4.2. Everything above and below it (header, route, blocks, context, Your answer, answer states) is W4 unchanged.

```text
Suggested by Hull                                  Why this answer
  Likely what you'd choose
  Use Anthropic with the same model tier.
  Because: you chose Anthropic the last 3 times OpenAI failed.
  [Use this answer ⌘↵]  [Edit]
Also suggested by lead
  Use Gemini.                                         [Use this]
```

- **Label**: "Suggested by Hull" for a model proposal. A suggestion the asking seat or a lead supplied keeps the W4 label "Suggested by {seat}" and has no confidence words, because Hull did not evaluate it.
- **Both present**: Hull's proposal comes first and owns ⌘↵. The seat's suggestion follows as "Also suggested by {seat}" with a plain Use this button and no shortcut. If they are the same answer, show one block with both labels: "Suggested by Hull and lead".
- **Abstain**: the block shows "Suggested by Hull", the abstention words and no proposed answer. A seat suggestion, if any, still shows below it.
- **Why this answer** is a compact text button at the right of the label row. Its tooltip and label: "Why this answer, {n} beliefs, {m} sources".
- **Stale**: "Out of date, refreshing" replaces the proposal. Use this answer is disabled until the refresh lands, and manual answering stays usable. A refresh never changes a draft the user is editing.
- **Use this answer** and **Edit** send through the W4 answer flow, so every W4 4.3 state applies unchanged. The record keeps which proposal and revision was used.

## 5. Import

Flow: choose files, scanning, preview, done. It all happens in one sheet, with steps shown as plain text ("Step 2 of 3: Review"), not a progress stepper.

- **Choose**: native file picker. Before anything is read, show the accepted formats from M0 and the size limit. A second line explains that "Imported text stays on this Mac unless you approve sending it to a provider."
- **Scanning**: determinate progress where possible ("Read 3 of 5 files"), with Cancel. Cancel leaves nothing adopted and shows "Import cancelled. Nothing was added."
- **Preview**: a list of candidates, each a proposed belief statement with its source file and an excerpt reference (file and line, not the private text in diagnostics).
  - Per-row buttons: Adopt and Reject. Keyboard: A adopts and R rejects the focused row, then focus moves to the next row.
  - Footer: "{n} adopted · {m} rejected · {k} left", plus the buttons Adopt all remaining and Done.
  - Rejected rows stay visible with "Rejected" in `text_faint` and Undo, until Done.
  - A retry never brings back rejected candidates. The footer says "{m} rejected earlier, not shown" when that applies.
- **States**:

| State | Treatment |
| --- | --- |
| Nothing found | "No preferences found in these files." with Choose other files |
| Partial failure | Per-file row: file name, "Couldn't read: {reason}" in `status_error` with ✕ glyph, Retry this file. Other files' candidates remain reviewable |
| Encoding error | "Couldn't read: unsupported text encoding" for that file, same treatment |
| Over limit | "Too large to import (limit {limit})" before reading |
| Permission denied | "Hull doesn't have access to {file name}" and Choose again. Never show the path contents |
| Duplicate | Candidate marked "Already known" in `text_faint`, adopting it does not add weight |

The reference for the per-file failure banner and for listing rejected items is section 9.

## 6. Controls

These are three separate controls on the Controls segment. Each is a row with a switch, a one-line explanation and the current state in words.

| Control | Explanation line | Dependency |
| --- | --- | --- |
| Learn from my answers | "Hull updates its understanding from your answers and corrections." | Off pauses learning. The current model stays usable if the next control is on: "Learning paused. Using the model from {date}." |
| Use Hull's understanding | "Suggest answers in the inbox based on what Hull understands." | Off also turns off the next control and invalidates pending suggestions. The next row shows disabled with "Needs Use Hull's understanding". |
| Let the lead answer for me | "Within tested topics, the lead may answer for you and log it for review." | Disabled unless the previous control is on and an evaluation has been accepted. Otherwise shows "Not available yet: Hull hasn't been tested enough." Turning it off only stops answering for you. Suggestions in the inbox keep working. |

- **App-wide indicator**: when learning is paused, a quiet line "Learning paused" in `type_meta` `text_muted` sits at the right of the W4 inbox filter row, before the project chip. When suggestions are off, it reads "Suggestions off" instead. No banner, since neither is an error.
- **Order**: switch order and Tab order follow the dependency, from top to bottom.

## 7. Answered for you

This extends the W4 Answered filter. It adds no new destination.

- **Filter**: a fourth segment in the W4 filter row, "Answered for you {n}", after Answered. {n} is the unreviewed count, hidden at 0. It is not added to the Waiting on you count, the sidebar Inbox count or the Dock badge, because an automatic answer does not wait on you. Answered still lists these entries too, marked "by lead for you".
- **Row**: a W4 two-line inbox row. Line 1: the glyph (below), the question, and the age. Line 2: "{project} · lead answered for you · {answer}", truncating at the end.
- **Entry**: the W4 decision detail with the answer area replaced by: the answer given, the confidence words (section 4), "Why this answer" and the time. Unreviewed entries have an 8 px hollow circle glyph in `text_muted` (the U2a glyph size) plus the text "Not reviewed". They do not use `status_*` colors: amber means "needs input" in U2a, and an unreviewed log entry does not block anything.
- **Delivery**: the W4 4.3 status line still shows, with the actor "lead, for you". For example "Delivered to impl · 09:12".
- **Notifications**: none. An automatic answer is not in the W4 6.1 list.
- **Actions**:
  - **Mark reviewed** turns into "Reviewed by you · {time}". It is idempotent.
  - **Correct** uses the W4 "Send a correction" path, pre-labeled "Correction". The entry then shows "Corrected · {time}".
- **Copy rules**:
  - Never "Approved". The text near Mark reviewed reads "Reviewed means you've seen it. It doesn't approve any action or accept the task."
  - After correcting, if the original answer already caused an effect, say "Your correction is recorded. Anything already done because of the earlier answer was not undone."

## 8. Remove and forget

The confirmation is a sheet modeled on the referenced scoped confirmation (section 9). It contains:

- **Title**: "Remove {source name}?" or "Remove this belief?"
- **Body**, a list:
  - "Removes {n} beliefs that came only from this source."
  - "Updates {m} beliefs that also have other sources."
  - "Suggestions using it will refresh."
  - "Kept: the audit log of past answers, and backups under your retention setting."
  - "Does not delete the original file or anything outside Hull."
- **Buttons**: Cancel (default, focused) and Remove (destructive, in `status_error` text on `surface`). The Return key does not trigger Remove. Cmd-Delete does.
- **After removing**, a pending line reads "Rebuilding understanding…" until done. Proposals that relied on the removed source show "Out of date, refreshing".

## 9. Reference board

Every Mobbin screen was returned by `search_screens` (platform web) for the query shown, re-run on 2026-10-21, and inspected at full resolution.

| Use | Reference | What to take | What not to take |
| --- | --- | --- | --- |
| Explicit edits kept separate from inferred context | [ChatGPT personalization](https://mobbin.com/screens/fe169df1-f811-4c85-b28e-7dc0dad115e3). Query: "personalization settings custom instructions about you". Shows style and tone dropdowns, custom instructions and About you fields. | Plain labelled sections for what the user states directly. | Personality dropdowns (the brief forbids a persona quiz). |
| Scoped removal confirmation | [ChatGPT delete saved memory](https://mobbin.com/screens/dd9efafc-19e8-4f22-a3da-f2b3b0ec7a71). Query: "delete saved memory confirmation dialog". Shows the selected memory, a consequence sentence and separate Cancel and Delete. | The item being removed shown inside the dialog, with the consequence in one sentence. | Treating it as proof that deletion propagates. |
| Import review with items needing attention | [Attio import, review values](https://mobbin.com/screens/af56ead6-1252-4062-ae19-ebc4bcce76c7). Query: "review imported items accept or reject each before adding". Shows a four-step import with a "Needs review 3" group, a per-value warning and a one-line explanation. | A grouped "needs review" count, a per-item warning glyph with text, and Back/Continue kept in the footer. | The column-mapping step (Hull imports beliefs, not columns). |
| Per-item include or exclude before import | [QuickBooks import leads](https://mobbin.com/screens/5a8e242e-8f7e-4ea6-b16e-bcd44a6b69cc). Same query. Shows a per-row checkbox list with some rows excluded and a banner "Some leads are missing some information and can't be imported." | Per-row choice before commit, with a partial-failure banner that does not block the rest. | Uppercase headers and checkboxes as the only state signal (Hull uses explicit Adopt and Reject words). |

Gap: no inspected screen shows calibrated confidence words or a reviewed-but-not-approved log. Sections 4 and 7 are Hull's own design. M6c's native walkthrough proves them, not a reference.

## 10. Acceptance checklist (M4, graded before and during M5)

These rows apply the U2a checklist (C1-C14 in [slice-04-workbench.md](slice-04-workbench.md#8-visual-acceptance-checklist)) to the slice 06 surfaces, plus the checks specific to this slice. A failing row is a finding in `proof/visual-review.md`.

| # | Check | Pass rule |
| --- | --- | --- |
| M4-1 | Tokens | Every value maps to a U2a token. No new colors, sizes or radii (C3). |
| M4-2 | Contrast and themes | C1, C2, C7, C8 hold on the model sheet, import sheet, controls and Answered for you, in both themes. |
| M4-3 | Not color-only | The origin label, confidence words, "Not reviewed" and import failure are all readable in grayscale (C10). Confidence words and Answered for you metadata never use `status_*` colors. |
| M4-4 | Keyboard | Full keyboard path: open from Cmd-K, switch segments, Correct, Remove (Cmd-Delete), Adopt/Reject with A/R, Adopt all remaining, Mark reviewed. Focus is visible throughout (C4), and Escape returns focus to the origin. |
| M4-5 | VoiceOver | Each belief reads as "{statement}, {origin}, {reason}, {source count}, {scope}". Each proposal reads its confidence words. Reading order matches the visual order. |
| M4-6 | IME and editing | The Correct editor and the import file names accept IME composition (Japanese and Chinese input tested) without committing early. Text in belief rows, reasons and Answered entries can be selected and copied. |
| M4-7 | Truncation and minimum size | Long statements, file names and reasons follow U2a truncation. At 760 x 480 both sheets fit and scroll with their footers visible (C5, C6). |
| M4-8 | Reduce Motion | Sheets appear without animation (C9). |
| M4-9 | Copy | Section 4 words only, and no "Approved" for review. Plain sentences, sentence case, no em dashes (C13). |
| M4-10 | States | Every state in sections 3 to 8 is screenshotted on fixture data in both themes: empty model ("Hull hasn't learned anything yet. It learns from your answers, or you can import material."), insufficient evidence, conflicting beliefs, import progress, partial failure, nothing found, encoding error, cancelled, permission denied, removal pending, learning paused, stale proposal refreshed, provider failure with manual answering usable, no evaluated confidence, pending and reviewed automatic answers, and correction after an effect. |
| M4-11 | Privacy | No screenshot, log line or diagnostic shows imported private text outside the preview itself. Error states name files, not contents. |
| M4-12 | W4 fit | The suggestion block (4.1) sits inside an otherwise unchanged W4 decision detail at 1280 x 800 and at 760 x 480 single pane. The answer area stays visible. ⌘↵ acts on Hull's proposal only when one is shown. Answered for you does not change the Waiting on you count or the Dock badge. W4-5 and W4-6 still pass with suggestions on. |

Unverified: no slice 06 UI exists, and the W4 brief is itself unbuilt. This brief is checked against the plan, U2a, the palette brief and W4 only. Native screenshots, VoiceOver and IME runs happen in M5 and M6c.
