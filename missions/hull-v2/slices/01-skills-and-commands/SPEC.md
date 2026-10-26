---
id: OPR.99.0.18.1
slice: 01-skills-and-commands
mission: hull-v2
status: planned
stage: planned
created: 2026-10-24
intent: "Reuse existing skill files and invoke named workflows with visible sources."
depends_on: ["OPR.99.0.17"]
---

# Slice 01: Skills and commands

First in V2, in the approved mission queue. Reconciled against main `79f9e576` and [merged research #492](../../../../docs/research/hull-v2-skills-and-commands.md) on 2026-10-25. [GOAL-V2](../../../../GOAL-V2.md#01-skills-and-slash-commands) supplies Hull's defaults. Claude's metadata-first loading and Jcode's eager in-memory bodies are different implementations, not interchangeable compatibility claims. Hull chooses metadata-only prompt indexing and explicit on-demand body loading. One autonomy switch and no consequence-based approval holds apply unchanged. Imported metadata never grants permissions.

## Observable requirements

1. **Project-scoped discovery.** A seat sees project and user `.agents/skills/<name>/SKILL.md` and `.claude/skills/<name>/SKILL.md`, with required name/description, source path and useful malformed/duplicate diagnostics. Discovery uses the seat's active project, never a daemon-wide working directory. Project wins over user, `.agents` wins within a scope. Valid entries remain usable when another file is bad. Do not silently import files into a new directory or claim plugin, enterprise, account-synced or nested-directory discovery in this first slice.
2. **Explicit progressive loading.** Only names/descriptions enter the bounded skill index, with omissions shown. `skill(name)` and `/name trailing text` select the same registry entry, load its body and resolve supporting resources relative to its source while retaining existing file-tool root checks. Longest registered slash name wins before trailing arguments are parsed. Invocation records source and loaded content in the transcript; disk refresh affects the next invocation, not prior context. Honor explicit metadata disabling model invocation without turning metadata into a tool-permission matrix. Automatic relevance selection is not required for acceptance.
3. **Visible custom commands.** Project/user `.agents/commands/<name>.md` and legacy `.claude/commands/<name>.md` become prompt-backed commands with deterministic `$ARGUMENTS`, `$1` to `$n`, quoting/missing-argument behavior and checked `@file` expansion. The expansion is a labelled instruction layer attached to the original message. Do not execute shell escapes implicitly. Built-ins win name conflicts, then custom commands, then skill shortcuts; show the losing source rather than silently hiding the collision.
4. **Honest app/CLI invocation.** Composer slash discovery, filtering and the command palette expose source, description and keyboard invocation through the same Runtime registry used by CLI. Empty, unavailable and failed loads explain the next step. Refresh/restart rediscovers configured files without another authoritative app cache or duplicate invocation.
5. **Built-ins stay operations.** `/help`, `/init`, `/compact`, `/clear`, `/model` and `/undo` dispatch to their underlying operation rather than being mistaken for skill files. Implement a missing operation before advertising it as usable. `/clear` retains durable work/transcript, `/init` previews rather than silently overwriting instructions, and compact/undo reuse V1 behavior and ownership. A built-in cannot bypass human control, cancellation or harness limits.

## Proof contract

- [ ] A real seat loads a skill on demand and a user invokes a custom command with arguments/file context through app and CLI; source, original message and expansion are visible.
- [ ] Project isolation, duplicates/malformed files, longest-name parsing, disabled model invocation, refresh/restart and missing resources have the specified outcomes. Existing built-ins remain distinct operations.
- [ ] Running-app evidence covers keyboard discovery and empty/error states. Normal local checks, one review and the existing designer pass apply. No new gate or mandatory test suite, and no planned capability is marked shipped.
