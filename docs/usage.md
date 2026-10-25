# Using Hull

Hull is pre-alpha software. Screens and workflows are still changing, so treat the details here as a guide to the current build rather than a promise that every path is complete.

## Find actions, commands and skills

Press **⌘K** to open the command palette. Search for a seat, app action, project command or skill, then press Enter to select it. App actions show their keyboard shortcuts in the results.

Project and user prompt commands and skills appear in the same searchable palette. They are also available by slash name in the new-work flow. Selecting a prompt command opens the composer and keeps any text you typed after the command name as its arguments.

Hull discovers prompt commands from these folders, in precedence order:

1. Project `.agents/commands/`
2. Project `.claude/commands/`
3. User `.agents/commands/`
4. User `.claude/commands/`

Each command is a Markdown file whose filename becomes its slash name, such as `review-diff.md` for `/review-diff`. Its body contains the instructions. Optional YAML frontmatter can provide a short `description` for palette search. Use `$ARGUMENTS` for all text after the command name, or `$1`, `$2` and so on for individual arguments.

Skills are discovered from the matching `skills` folders. Each skill lives in its own directory and uses a `SKILL.md` file with YAML frontmatter containing `name` and `description`, followed by the skill instructions. For example:

```text
.agents/skills/review/SKILL.md
```

```markdown
---
name: review
description: Review a change for correctness and regressions
---

Read the diff, identify actionable bugs, and explain their impact.
```

Project definitions take precedence over user definitions with the same name. Built-in slash commands include `/clear`, `/compact`, `/help`, `/init`, `/model` and `/undo`. Built-ins take precedence over custom commands, which take precedence over skills when names collide.

## Saved work plans

Seats can keep a structured work plan with steps and statuses. The plan is scoped to the seat, persists with Hull's stored project data, and is shown in the seat view. Project home can show the same saved plan for seats that have steps. Expand **Work plan** to review progress, and use **Refresh** to reload it. Empty, loading and failed reads are shown explicitly.

The plan is a record of steps within a seat's work, not a separate task queue. The seat updates its plan through the Runtime todo tool; the app currently presents and refreshes the saved projection.

## Project shell and background commands

The Runtime provides a project-scoped shell tool for seat work. Commands run from the active project's checked root. A command can run in the foreground, or start in the background and return a task handle. The seat can use that handle to read bounded output and status, or cancel the job. Completed commands report their output and exit status.

Background jobs belong to the active run. Hull cleans up owned processes when that run ends, and does not blindly restart a job after app restart. If a handle is no longer available, the result is reported as unavailable or uncertain rather than as a successful completion. This shell tool is separate from the human-operated Terminal tab.

## Away mode and unattended work

The Away switch and return briefing are still in progress and have not received end-to-end app acceptance. Do not treat Away mode as a finished user workflow in this pre-alpha build.

Unattended Runtime work defaults to **20 tool rounds per seat**, followed by one final model response with tools disabled. The limit is a saved per-seat Runtime setting, not an immutable constant. In the seat view, use **Decrease**, **Increase**, **Unlimited**, or **Default** to change a seat's limit. From the CLI, run `hull seat SEAT_ID turn-limit N`, `hull seat SEAT_ID turn-limit unlimited`, or `hull seat SEAT_ID turn-limit default`. `default` restores the 20-round default. Interactive user-to-seat messages do not use this unattended turn ceiling. Other autonomy guardrails and the complete Away flow are still being validated.

## Related

- [README](../README.md) for setup and current project status.
- [Autonomy design](architecture/autonomy.md) for the in-progress behavior and acceptance gaps.
