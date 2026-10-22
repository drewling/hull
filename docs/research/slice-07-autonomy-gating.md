# Slice 07 autonomy: how comparable tools gate unattended actions

Checked 2026-10-22 UTC for GOAL.md requirement 10 and the slice 07 PLAN research input. This is dated evidence for A0 and A4. It is not a product decision and does not prove any tool is safe. Earlier research stays in [away-mode-briefing.md](away-mode-briefing.md) and [decision-inbox.md](decision-inbox.md). Nothing here changes the accepted no-expiry policy.

## Sources and dates

| Source | Checked | Type | What it establishes |
|---|---|---|---|
| [Claude Code, configure permissions](https://code.claude.com/docs/en/permissions) | fetched 2026-10-22 | Vendor docs | Rule order, what each mode asks, and the actions no mode auto-approves |
| [Claude Code, choose a permission mode](https://code.claude.com/docs/en/permission-modes) | fetched 2026-10-22 | Vendor docs | Mode ladder, classifier role, default behaviour for non-interactive runs |
| [Claude Code, configure auto mode](https://code.claude.com/docs/en/auto-mode-config) | fetched 2026-10-22 | Vendor docs | Classifier trust scope, allow and deny lists, where policy may be read from |
| [GitHub Copilot cloud agent overview](https://docs.github.com/en/copilot/concepts/agents/cloud-agent/about-cloud-agent) | fetched 2026-10-22 | Vendor docs | Scope of work and session limit |
| [GitHub Copilot cloud agent risks and mitigations](https://docs.github.com/en/copilot/concepts/agents/cloud-agent/risks-and-mitigations) | fetched 2026-10-22 | Vendor docs | Push, merge and workflow limits, and automation tool selection |
| Goose, OpenHands, OpenRig | as cited in [away-mode-briefing.md](away-mode-briefing.md), 2026-10-21 | Repo research | Not re-fetched today. Not repeated here |

Excluded: three unverified search leads (an abacusai-bot pull request, a cucucachu issue and a Copilot discussion). They were not opened, so no claim relies on them.

## Findings

### 1. Deny outranks every other layer

The Claude Code docs order its checks as deny, ask, allow, and say the first match wins regardless of how specific each rule is ([permissions](https://code.claude.com/docs/en/permissions), fetched 2026-10-22). Their modes leave deny rules in force even under bypass ([modes](https://code.claude.com/docs/en/permission-modes), fetched 2026-10-22). For Hull this means the never-list belongs in a deny layer that runs before any delegated answer or classifier.

### 2. Stated intent in conversation is not a durable boundary

Claude Code says permission rules are enforced by the tool, not the model. Instructions in a prompt or project memory shape what the model tries, but do not change what is allowed. The auto-mode docs also warn that a boundary stated only in conversation can disappear when context compaction removes the message ([auto-mode config](https://code.claude.com/docs/en/auto-mode-config), fetched 2026-10-22). Hull's away policy and never-list therefore belong in stored policy, not in chat history or a summary.

### 3. Unattended runs fail closed by default

Non-interactive runs in Claude Code start in manual mode from v2.1.302, and calls that need approval are denied unless an allow rule, hook or callback approves them. A `dontAsk` mode auto-denies anything that would prompt, and the docs recommend it for locked-down CI ([modes](https://code.claude.com/docs/en/permission-modes), fetched 2026-10-22). This matches the slice 07 PLAN rule that an unknown action stays held in the inbox.

### 4. The classifier is a second gate, and general requests carry no authority

In auto mode a background classifier reviews each action. Deny and explicit ask rules run before it. The docs say a general request does not authorize a specific risky action: asking to "clean up the repo" does not authorize a force push, while naming the force push does ([auto-mode config](https://code.claude.com/docs/en/auto-mode-config), fetched 2026-10-22). This supports the PLAN's refusal to turn "take care of things" into blanket access.

### 5. Project files should not widen unattended authority

The auto-mode classifier takes its `autoMode` block from user settings, managed settings, the `--settings` flag or inline SDK JSON. It skips project settings files, since a repository or a build step could otherwise write its own allow rules ([auto-mode config](https://code.claude.com/docs/en/auto-mode-config), fetched 2026-10-22). Hull's away policy should therefore sit in app-owned user storage, and no file a seat can edit should widen it.

### 6. Command-prefix rules miss variants

Prefix-style ask rules miss reordered variants: the auto-mode page gives `git -C <dir> push` as one that a `git push` rule does not catch, and suggests a pre-tool hook for full-text inspection ([auto-mode config](https://code.claude.com/docs/en/auto-mode-config), fetched 2026-10-22). Hull should therefore classify structured effects by action class and destination, not by command text. The slice 07 PLAN already asks for classification of structured capabilities.

### 7. External destinations are opt-in

By default the classifier trusts only the working directory and the repository's configured remotes. Pushes to another organization and writes to a team bucket stay blocked until the user names them ([auto-mode config](https://code.claude.com/docs/en/auto-mode-config), fetched 2026-10-22). For Hull, an unlisted destination should be held, not sent.

### 8. A cloud agent cannot approve or merge its own work

GitHub's cloud agent can push to one branch only, cannot run `git push` directly, cannot mark its pull request ready, and cannot approve or merge. Its workflows wait for a writer to approve them, and a rule blocks the requester from approving the agent's pull request ([risks and mitigations](https://docs.github.com/en/copilot/concepts/agents/cloud-agent/risks-and-mitigations), fetched 2026-10-22). Hull's analogue: a seat must not approve its own held items. Automations let the user choose exactly which tools they may use, and ignore events from users without write access unless opted in (same source).

### 9. Hard session limits are stated

GitHub's cloud agent sessions stop after 59 minutes, and the limit cannot be extended ([cloud agent overview](https://docs.github.com/en/copilot/concepts/agents/cloud-agent/about-cloud-agent), fetched 2026-10-22). This supports ADR 0002: Hull should not promise continuous execution while Quit or sleep stops the coordinator.

### 10. No primary source for away briefings

None of the three vendor pages describes a return briefing. The repo's current evidence for it is product references (Slack, Linear, Sketch) in [away-mode-briefing.md](away-mode-briefing.md) and in the A4 designer brief. Those show presentation patterns, not decision records. The gap stays open.

## Gaps

- No primary source for a "while you were away" briefing in a comparable coding agent.
- The Mobbin screens cited in the A4 brief were not reinspected by this seat. The designer brief records a 2026-10-22 reinspection.
- The Claude Code fetches were truncated before the full default block-rule list. The list was not read in full, so this survey does not describe its exact wording.

## Implications for slice 07

- Put a deny layer before any delegated answer, as in finding 1.
- Keep the never-list in app-owned user storage, with no project-file override (findings 2 and 5).
- Hold unclassified tools and unlisted destinations (findings 3, 7).
- Classify structured effects, not command prefixes (finding 6).
- Block a seat from approving its own held items (finding 8).
- Do not promise unattended execution beyond the awake coordinator (finding 9, ADR 0002).
