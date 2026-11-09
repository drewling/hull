# Shared patterns

Build screens with shared components in `crates/app/src/components/` and tokens in `theme.rs`. Compare with [Cursor agent chat](references/mobbin/01-cursor-agent-chat.webp) and [Devin agent chat](references/mobbin/03-devin-agent-chat.webp). Use gpui-component buttons, tags and icons where appropriate.

- **Header:** title, optional status, one primary action and overflow. Put muted metadata below; omit unknown values. Use `page_title` for plain page titles.
- **Status:** a non-clickable pill with dot or pending spinner, short label and explanatory tooltip.
- **Plan:** compact full-width rows with state icons. Show a blocked reason on a second line.
- **Messages:** user messages in bordered raised cards; assistant text on the background; tool and system details compact and expandable. Separate turns with space, not rules.
- **Buttons:** one high-contrast primary per screen, bordered secondary, ghost icon actions with tooltips, and danger styling for destructive actions. Use the theme's hover, pressed, focus and disabled states.
- **Tokens:** use `theme.rs` for spacing, typography, heights, widths, radii and colors. Use `CONTROL_RADIUS` for controls, `SURFACE_RADIUS` for cards and dialogs, square interactive rows, and full rounding for pills. A component-only size may be a named local constant. Computed sizes and 0/1 px borders are exceptions.
- **Portable import notice:** place one bordered raised notice in the screen's centered column. Show the result, a retryable “Choose another folder” action when available, and “Dismiss”. If another project change is in progress, explain that and offer only Dismiss. Actions are keyboard accessible and Escape dismisses a focused notice.
- **Wording:** describe the user's work and available action. Keep scheduler, store and runtime internals out of labels and notices. Screen-specific status phrases belong in the screen spec.
