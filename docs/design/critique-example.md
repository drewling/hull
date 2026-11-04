# Example of a deep UI critique: PR #1713 (idle seat /compact), "after" frame

Use this as the bar. Every finding has a location, what is wrong, the reference or spec line it breaks, and a fix.
Sources: after.png / before.png from the PR, docs/design/screens/seat-view.md, docs/design/ia/seat-view-zed.webp (Zed agent thread), zeron docs/screenshots/appshots/appshots-chat-light-700.png.
Note: Zed ref is dark and Zeron ref is a different layout, so compare structure, density and rules, not pixels.

## What passes (measured)
- Chat column about 684pt, composer about 719pt, centred within 3px. Matches the 720 max rule.
- Title 15 semibold, meta line muted. Matches spec.

## Defects, worst first
1. The compaction summary is shown as a "You" message. It is system text attributed to the user. Zed and Zeron never attribute generated text to the user. Fix: render a divider row "Context compacted" with the summary collapsed behind it.
2. The summary is eight double-spaced "Label: None." lines filling the viewport. Unstructured, no hierarchy, no collapse. Spec says tool and system output is a collapsed one-line row. Fix: collapse by default, show only non-empty fields.
3. The content is wrong: the summary says the user only asked for "hi", but the seat created todo.txt. The reviewer noted this as a nit. It is the feature's output being false, so it is a bug to block or file.
4. The only confirmation is a 12pt grey line under the composer, and /compact is still in the input after success. Either the input is not cleared or the frame was taken early. Say which. Also the status line pushes the model picker down 34px, so the composer jumps.
5. Two rules above the title: an empty 34px bar with a rule, then the header with a second rule. Spec: one rule under the header. About 60px of dead vertical space.
6. First message clipped at the top edge at y 175, with a sliver of its copy icon visible. Hard cut, no fade or scroll affordance.
7. A copy icon on every message, always visible. Zed and Zeron show actions on hover. In the before frame that is 12 icons of noise.
8. Role labels ("Assistant", "You") above every block. Zed: reply is plain text, no label, no bubble. Zeron: user in a soft bubble, assistant plain. Hull's labelled blocks read as a log, not a conversation.
9. Composer is a card containing a bordered input with a 2px blue focus ring: a box inside a box. Zeron is one rounded container, no inner outline. Spec says reuse ComposerPill. Also a square bordered mic beside a round filled send: two control shapes.
10. Status chip says "Idle", which is not in the spec chip list. It floats about 90px left of the overflow button with no alignment to the edge.
11. Sidebar: selected row is a full-bleed square grey bar, where Linear and Zed use an inset rounded highlight. "Seats" is title case while PROJECTS and TOOLS are caps. "What Hull has learned" uses a person-in-circle icon. The away toggle off-state is very low contrast.
12. Before frame (staging, not this PR but visible on main): raw "hull_hook.SessionStartComplete: 0 handler(s)" and a full sha256 in chat. Internal plumbing shown to the user. Spec: collapsed tool rows.

## What the review should have said
Not "after frame needed". It should have: put the frame beside seat-view-zed.webp, listed defects 1 to 5 with locations, marked 1 to 3 as blocking, and sent 4 to 11 to the UI seats' queues worst first.

## Layer 2: product and UX decisions (ask these before pixels)
A review has two passes. Pass A is "should this exist like this?" Pass B is the visual list above. Pass A can make half of pass B moot.

P1. Why does the user ever type /compact? Zed shows context used (20k / 200k) in the header, so compaction is a decision the user can see coming. Hull shows no context meter, so /compact is a blind command. Product call: show usage in the header meta line and auto-compact with a quiet divider, keep /compact as the power-user path. This PR fixes the error but never asks.
P2. Should the summary be visible at all? It is model-internal context ("untrusted reference only"). Showing it as chat content is a product leak, not just a styling bug. Default: a one-line "Context compacted" divider, summary behind a disclosure.
P3. Slash commands are typed text with no hint. The composer placeholder and no autocomplete mean nobody can discover /compact. Zed's placeholder says "@ to include context". Decide: command menu on "/".
P4. Typing takes control (spec seat-view.md). The after frame has text in the composer yet the chip still says Idle and there is no "You have control" or notice. Either the spec is not built or the frame is staged. Flag the contradiction.
P5. Identity is repeated: sidebar "Lead", title "Lead", meta "Project lead", under a "Seats" label with one item. What is a seat to a new user? Name by job ("Project lead") once.
P6. "Auto · claude-haiku-5-5": Auto but names a model. Does Auto choose, or is this fixed? The user cannot tell what they are paying for or who is answering.
P7. Before frame: system hook lines and a sha256 in the main chat. Product decision on what a transcript is for: the user's conversation, with activity collapsed. Debug detail belongs behind a "Show activity" toggle.
P8. "I'm away" toggle sits in the sidebar footer with no explanation of what changes. A switch with consequences needs a label that says them.
P9. PR scope: a fix to make /compact not error, delivered with a frame showing the new behaviour is confusing. Reviewer should ask whether the PR solves the user's job ("keep a long chat going") or just removes an error.

## Review output format
1. Verdict: ship / ship after fixes / block.
2. Product questions (P-list), each with a recommended answer. Anything needing Tayo goes to product-partner.
3. Visual defects (numbered, ranked, location + reference + fix).
4. Blocking list (wrong content, spec contradiction, regression, unrequested machinery).
