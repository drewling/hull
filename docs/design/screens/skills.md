# Settings > Skills
Job: See which reusable instructions agents can load and add a skill from a public GitHub repository.
Primary action: Inspect a skill or start an addition; installing requires an explicit scan, destination preview and confirmation.

## Layout
Skills shows a title and description, filter, Discover skills action, result count, completeness notice and rows with name, up to two lines of description, a quiet source label and enabled switch; the detail page has the full description. Manage skill folders and Discover skills are page actions on the title line. The source label, "Project", "User" or "Built in", sits left of the switch. A third line appears only for "Not used: this project has one with the same name" (or "your user folder", "another folder"), "Status unknown" or "Update available"; the switch alone says whether it is on. The whole row opens the skill; the switch only toggles it. Rows have no lines, cards or icons ([Settings](settings.md)). Manage skill folders opens a dialog to add or remove User and Project folders; removing a folder leaves its files in place.
The filter, command palette and slash suggestions match names and descriptions. Exact names come first. Words may be reordered or hyphenated, and longer words tolerate a single typo. Choosing a suggestion fills the composer. Typing a space after a slash command starts its arguments.
A skill row opens its details: description, switch, source, View instructions, Reveal in Finder for file-backed skills, and Delete skill when allowed. A Status row appears only when the skill is not used or its status is unknown. Confirming deletion removes only that SKILL.md.
Discover shows Back to skills, filter, Manage repositories and Add repository. Suggestions are not registered until Add and scan; scans start only on an explicit action. Candidate rows show source metadata and an add preview.
Choose a registered User or current Project Skills folder. Show the sanitized destination resolved by Hull and install status before confirmation. Ellipsize the parent from the start when needed; show the complete final component, wrapping it as needed. Keep the full destination available as an accessible label and tooltip. The body scrolls while the footer stays pinned; existing targets are never overwritten.

## States
| State | What shows |
|---|---|
| Loading or unavailable | Loading feedback, or a clear "Hull isn’t ready yet" message; no invented skills or destinations. |
| Empty or filtered | Explain no skills, repositories, scans or matches; suggestions stay unregistered until chosen. |
| Incomplete scan | Keep returned candidates visible and label results incomplete; never imply a complete listing. |
| Detail | Show source and status; deletion confirmation names SKILL.md and says other files stay in place. |
| Add preview | Show the sanitized target; Ready, conflict, rejected and failure states remain distinct. Only Ready after an explicit preview enables Add skill. On conflict, Check destination performs a fresh preview only, so a user can recheck after resolving the conflict; it never installs or overwrites. Disable it while busy or without a destination. |
| Adding or unknown result | Adding is non-cancellable. An uncertain result asks the user to verify the target; Hull never replays the install automatically. |
| Long destination | Use a leading ellipsis for the parent as needed and wrap the complete final component, including unbroken names. |

## Keys and references
Tab and Shift-Tab follow visible controls. Enter and Space activate focused controls. Escape closes an idle dialog; it does not cancel an addition already confirmed. Back to skills is disabled while adding. See [Settings > Shortcuts](settings-shortcuts.md) for the shared shell and Gorgias/Writer references; Mobbin images are learn-only.
