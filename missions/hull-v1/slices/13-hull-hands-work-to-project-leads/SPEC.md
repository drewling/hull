---
id: OPR.99.0.17.13
slice: 13-hull-hands-work-to-project-leads
mission: hull-v1
status: active
stage: wip
created: 2026-10-30
intent: "Let Tayo ask Hull to hand work to a project lead and follow it to completion."
depends_on: []
---

# Slice 13: Hull hands work to project leads

Hull is the primary conversation. Tayo asks for work in plain language without first opening a seat. Hull routes project work to that project's default lead, and the lead delegates to its team. This slice covers Hull-to-project-lead routing, not team management already owned by hull-v2 slice 04. No new approval gate or second work queue.

## What must work

1. Hull resolves the intended project from the request and available context. If more than one project could be meant, it asks which one rather than guessing. With no suitable project or lead, it gives an actionable next step and does not claim work was sent.
2. Hull uses the existing `project.delegate_work` path and the project's default lead. Preserve its atomic owned work, pinned instruction and owner wake, trusted project identity, replay safety and existing autonomy limits. A retry or restart must not duplicate a delegation. Ordinary work does not require an extra approval.
3. The Hull transcript says where work went and links to the lead's seat feed. It shows meaningful progress, results and failures from the actual work, including after restart, without fabricating completion. User can open the feed and return to Hull. Unavailable or failed routing is explicit and leaves the request recoverable.
4. Remove the temporary chat-only composer notice when delegation works. Keep ordinary Hull conversation and drafts working. The app must not silently route ambiguous requests or expose another project's data.

## Existing seams

The current `host_conversation.rs` provider path is plain text without tools or project authorization. `host_config.rs` registers `project.delegate_work` for a trusted project context; `project_lead.rs` provides `ensure_default_project_lead`. Bridge these existing boundaries rather than granting a host prompt unrestricted project authority. The app's Hull conversation and seat feed remain the visible surfaces. GOAL.md item 9 defines the lead hierarchy.

## Proof contract

- [ ] In the running app, a plain-language request reaches the correct project's default lead, appears in Hull with a working seat-feed link, and reports real progress and result. A tiny real-model run uses Claude Haiku 5.5 on low effort and a minimal prompt.
- [ ] Multiple-project ambiguity asks the user, and missing project, unavailable lead, routing failure and interrupted/retried submission are honest and do not create duplicate work.
- [ ] Restart retains the transcript and delegation relationship. Ordinary chat and draft recovery still work; the temporary composer notice is gone.
- [ ] Designer checks the actual app flow by mouse and keyboard. One independent review and normal project checks pass before merge.
