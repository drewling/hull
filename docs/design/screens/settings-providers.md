# Settings > Providers: available models
Job: See every model Hull can use right now, grouped by the configured provider that offers it: Codex, Claude, OpenRouter and each OpenAI-compatible instance.
Primary action: none. Discovery runs when the page opens; no control on this screen is inert.

## Layout
The Providers page has two sections, in this order:
1. Subscription sign-in (Codex, Claude): the existing rows from [settings-shortcuts](settings-shortcuts.md). Unchanged by this spec.
2. Available models: heading "Available models", then one group per configured route. Each group has the provider name as its heading (for example "OpenRouter", or "OpenAI-compatible" with the route's model source as secondary text when several instances share the name), a muted status line, and the discovered model ids as plain rows in the order discovery returns them.

A group's status line is one of:
- "Checking models…" while discovery for that route is running.
- "{N} models" when discovery returned N models; N may be 0, shown as "No models offered".
- "Could not check models for this provider." when discovery failed for that route.
- "Not checked before the timeout." when the overall deadline ended before that route finished.

Routes with a credential shared from another route (alias) show "Uses the sign-in of {base route}" as their secondary line, and are discovered like any other route.

A model id is shown only when discovery returned it. A configured model that discovery does not list is not added, and no model is shown from a static catalog.

## Partial results
Discovery keeps every route that finished. If any route failed or was not checked, the section shows the one-line notice "Could not check one or more connected providers." above the groups, and the failed or unchecked groups keep their own status line. The notice never claims that the list is complete.

## States
| State | What shows |
|---|---|
| Loading | Heading and "Checking models…" in each group. No model rows until a route finishes. |
| Populated | Each group lists its discovered models; each status line states its count. |
| Partial | Groups that finished show models; failed or unchecked groups show their status line; the section notice is shown. |
| Timed out | Section notice "Checking connected provider models timed out. Try again."; routes not finished show "Not checked before the timeout."; finished routes keep their models. "Try again" is text only: the screen has no retry control, and reopening the page checks again. |
| No routes | "No routes are configured." and "Hull uses only routes listed in the route file." No add action. |
| Unavailable | "Provider settings couldn't be read. Hull has no configured routes until the file is fixed." Shown instead of groups. |
| Subscription only | Sign-in rows show; the available-models section shows "No routes are configured.". |

## Keys and focus
Tab moves through the sign-in rows' existing controls, then to the section heading (not focusable). Model rows and groups have no focus stop, because they have no action. Screen readers announce each model row as "{model}, offered by {provider}".

## Data
Only Runtime's `discover_route_models` results and the route summary fields (`provider_name`, `oauth_provider`, `credential_route`, `allows_keyless`, `has_credential_metadata`) are shown. No key, token, account, base URL or raw error appears. Each route is one `discover_route_models` call, and a group shows "Checking models…" until that call returns.

## Open for Runtime and App
- Confirm `discover_route_models` returns the complete list for a route in one call; the adapter has no pagination in this path, so the spec assumes it does.
- App wires the existing discovery deadline and status copy (`MODEL_DISCOVERY_FAILED`, `MODEL_DISCOVERY_TIMED_OUT`) to these states, using the exact existing strings in the section notice.
