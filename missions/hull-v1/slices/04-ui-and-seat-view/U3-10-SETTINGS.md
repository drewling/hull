# U3-10: settings through the command palette

Status: scope for implementation and designer command naming, not shipped behavior.
Plan item: `04-ui-and-seat-view/U3-10`.
Lead direction, 2026-10-22: expose every supported user setting through the palette, including Light, Dark, System and Increase Contrast. This replaces the PLAN's earlier system-only appearance restriction for this item. System remains the default. No new settings screen is required.

## One setting authority

Use one small typed app-owned settings registry, not a second palette preference system. Each descriptor has a stable setting ID, value kind and allowed values, default, scope, current-value accessor and mutation action. The designer supplies labels and search aliases. Palette rows are derived from these descriptors and call the same mutation path as any future settings surface. Do not persist labels, palette rows or a second copy of current values.

Enum choices are explicit set commands, not ambiguous toggles. Boolean settings may toggle and must show their current value and resulting action. A selected enum choice is visibly current and setting it again is harmless. Do not expose internal constants as settings merely to populate the palette.

## Initial inventory and behavior

Inspected `crates/app/src/{main,palette,shell,theme}.rs` on main `7d41edd`:

| Setting or existing state | Scope for U3-10 |
| --- | --- |
| Appearance follows window/system appearance today | Add `System`, `Light`, `Dark` to the shared preference model. System continues reacting live to macOS changes. Explicit choices affect Hull only. |
| Increase Contrast follows macOS today | Add an app request to increase contrast. Effective contrast is system Increase Contrast OR the app request. Turning the app request off must not weaken the system accessibility setting. Show when macOS keeps it on. |
| Reduce Motion is a PLAN requirement, not an implemented preference found in these files | If the implementation introduces an app request, use the same registry and system-OR-app resolution. Do not advertise an operational toggle before motion consumers honor it. |
| Sidebar visibility, selected seat, detail tab and search | Existing navigation/view state and commands, not new durable preferences by default. Preserve their existing actions. |
| Fixture appearance/contrast environment overrides | Capture/testing inputs, never user settings or palette commands. |

No app settings module or durable preference store exists in the inspected source. “All settings” means every supported user-facing preference has a registry descriptor and palette action, not that this note invents fonts, density, notifications or other controls. Implementation must re-inventory any preferences added since this base and register them through the same path.

## Persistence and safety

Introduce one app-global preferences document in Hull's platform application-support directory, separate from project operational SQLite state. Keep a version and typed values with defaults for absent fields. Reuse an existing app preference owner if one lands before implementation instead of adding another file or service. One app-owned manager owns load, validation, atomic replacement and change notification to every window. Palette execution uses that manager, never writes the file directly. Serialize read-modify-write so two windows cannot silently lose each other's changes. Do not build a general settings framework or background service.

Persist the requested preference, not derived macOS values. Invalid or unreadable data uses safe defaults with a visible, redacted warning and does not silently overwrite the bad document. A failed write must not be presented as a successfully saved preference. Changing a setting updates existing windows without restarting. System changes still update effective values when applicable.

Runtime delivery policy, takeover, away mode, provider credentials and project/model configuration are not cosmetic app preferences. Their existing authority, receipts, confirmation and fencing remain intact. A palette entry may invoke their existing command, never bypass it through this registry. No secrets belong in the preference file.

## Naming handoff and implementation acceptance

Designer owns final command names, aliases, grouping and current/effective-state copy. Include distinct names for all three appearance choices, a contrast action with honest system-enforced state, and a consistent namespace for later registered preferences. Do not freeze new shortcuts here. The names are recorded in [palette brief 7.1a](../../../../docs/design/slice-04-palette.md#71a-settings-commands-u3-10).

Implementation acceptance is the real app path: invoke each supported preference from the palette, observe every open window, restart and verify the saved request, then change system appearance/contrast and verify precedence. Exercise invalid data and write failure without claiming persistence. Check that every registered setting is discoverable and existing navigation/control commands keep their authority. These are product checks for the implementation PR, not new CI or process guards in this docs task.

Reference checked 2026-10-22: [Zed visual customization](https://zed.dev/docs/visual-customization) exposes theme selection through palette actions that modify normal settings. This supports sharing setting authority with commands, not a claim that Zed exposes every setting as a boolean toggle. Reuse Hull's existing palette and its slice-04 reference board rather than introducing a new visual surface.
