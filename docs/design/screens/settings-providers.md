# Settings > Providers: configured routes
Job: See which models Hull can use right now, and which provider each one comes from. One row per configured route, so OpenRouter and each OpenAI-compatible instance appear as their own rows.
Primary action: none. This list is read-only until Runtime exposes route actions; no control here is inert.

## Layout
The Providers page has two sections, in this order:
1. Subscription sign-in (Codex, Claude): the existing rows from [settings-shortcuts](settings-shortcuts.md) (Providers row), with sign-in and status. Unchanged by this spec.
2. Configured routes: heading "Configured routes", muted count "N routes", then one row per configured route.

A route row shows, in order: provider name (for example "OpenRouter" or "OpenAI-compatible"), the model id as secondary text, and a muted status line. Rows are not sorted by provider; they keep Runtime order. When several routes share a provider name, the model id is the only distinguishing text, so it stays visible on every row and is never truncated before the provider name.
- Status line: "Uses {provider} sign-in" when `oauth_provider` is set; "Shares sign-in with {route}" when `credential_route` is set; "Key saved" when `has_credential_metadata` is true; "No key needed" when `allows_keyless` is true; otherwise "No key saved".
- A route with an alias (`credential_route`) shows its base route's name, not the raw id.

The raw route id appears only in the row's accessible description, never as visible text.

## States
| State | What shows |
|---|---|
| Loading | Section heading and muted "Loading configured routes…". No placeholder rows. |
| Empty | "No routes are configured." with one muted line: "Hull uses only routes listed in the route file." No add action. The wording avoids "providers", which would contradict a connected subscription row above it. |
| Unavailable | "Provider settings couldn't be read. Hull has no configured routes until the file is fixed." The file name is not shown. No retry control until Runtime exposes one. |
| Populated | Rows as above. Count matches the rows shown. |
| Subscription only | Only the sign-in section has rows; the configured-routes section shows the empty state. |

## Keys and focus
Tab moves through the sign-in rows' existing controls, then to the section heading (not focusable). Route rows have no focus stop until an action exists, so Tab never lands on a row without a control. Screen readers announce each row as "{provider}, {model}, {status}".

## Data
Only Runtime route summaries are shown: `provider_name`, `model`, `oauth_provider`, `credential_route`, `allows_keyless`, `has_credential_metadata`. No key, token, account, base URL or raw error appears. A route whose summary is missing is not shown. Model discovery is not implied: a model appears only when the route is configured.

## Open for Runtime
- Confirm the summary fields above stay stable and secret-free for OpenAI-compatible instances.
- Confirm which actions, if any, exist (for example refresh models). Until then no action appears.
