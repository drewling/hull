# Settings > Providers: available models
Job: See the models each configured provider returned when checked, grouped by the configured provider that offers it: Codex, Claude, OpenRouter and each OpenAI-compatible instance. The subscription sign-in rows above stay separate.
Primary action: "Check models". Discovery is a network request, so it runs only when the user selects it, never on page open.

## Layout
The Providers page has two sections, in this order:
1. Subscription sign-in (Codex, Claude): the existing rows from [settings-shortcuts](settings-shortcuts.md). Unchanged by this spec. Stored sign-in that is not verified live shows "Sign-in saved. Access is checked when a request runs." and never claims a live connection. Provider marks follow App's documented trademark constraints; neutral icons may replace them, with the deviation disclosed.
2. Model check results: heading "Model check results" with the provenance line "Models from the last check." (a time reference, not a completeness claim), a "Check models" button beside the heading (same label before and after a check), then one group per configured route. Each group has the route's `provider_name` as its heading, exactly as Runtime supplies it (for example "OpenAI", "Anthropic", "OpenRouter" or "OpenAI-compatible"). Duplicate names get a visible ordinal ("OpenAI-compatible · 1", "· 2"). Raw route ids never appear. Codex and Claude have no route-level display name, so their groups use "OpenAI" and "Anthropic". A group has a muted status line, and the discovered model ids as plain rows in the order discovery returns them.

Before the first check, every group reads "Not checked yet. Select Check models to list this provider's models." and has no model rows. "Check models" runs one discovery call per configured route, and is disabled while a check is running. Running it again replaces the groups' results. The button never changes its label, so the timed-out notice "Try again" refers to the same control.

A group's status line is one of:
- "Checking models…" while discovery for that route is running.
- "{N} models" when discovery returned N models; N may be 0, shown as "No models returned".
- "Could not check models for this provider." when discovery failed for that route.
- "Not checked before the timeout." when the overall deadline ended before that route finished.
- "Sign in to check models." for an OAuth route without credential metadata: that route is skipped, not unsupported, and makes no request.

Routes with a credential shared from another route (alias) show "Uses the sign-in of {base route}" as their secondary line, and are discovered like any other route.

A model id is shown only when discovery returned it. A configured model that discovery does not list is not added, and no model is shown from a static catalog.

## Partial results
Discovery keeps every route that finished. If any route failed or was not checked, the section shows the one-line notice "Could not check one or more connected providers." above the groups, and the failed or unchecked groups keep their own status line. The notice never claims that the list is complete.

## States
| State | What shows |
|---|---|
| Not checked | Heading, "Check models" enabled, and "Not checked yet." in each group. No network request until the button is selected. |
| Sign-in needed | Every route is an OAuth route without credential metadata: "Check models" is disabled, names stay visible, and each group says "Sign in to check models." With a mixed set, "Check models" stays enabled and only eligible routes are checked. |
| Loading | "Check models" disabled; each group shows "Checking models…". No model rows until a route finishes. |
| Populated | Each group lists its discovered models; each status line states its count. |
| Incomplete | Shown only when Runtime supplies a trustworthy incomplete signal (not available with `Vec<String>`). The group shows "Incomplete. Not every page of this provider's models could be checked." and the section notice "Some model results are incomplete."; the group never shows a silent partial list. Copy is provisional until App confirms it. |
| Partial | Groups that finished show models; failed or unchecked groups show their status line; the section notice is shown. |
| Timed out | Section notice "Checking connected provider models timed out. Try again."; routes not finished show "Not checked before the timeout."; finished routes keep their models. "Try again" is text only: the button is "Check models", and nothing runs again until the user selects it. |
| No routes | "No routes are configured." and "Hull uses only routes listed in the route file." No add action. |
| Unavailable | "Provider settings couldn't be read. Hull has no configured routes until the file is fixed." Shown instead of groups. |
| Subscription only | Sign-in rows show; the available-models section shows "No routes are configured.". |

## Keys and focus
Tab moves through the sign-in rows' existing controls, then to the section heading (not focusable). Model rows and groups have no focus stop, because they have no action. Screen readers announce each model row as "{model}, offered by {provider}".

## Completeness requirement
The user acceptance for P3-28 is every available model from each configured provider. The neutral heading "Model check results" is display copy, not permission to show fewer models.

Design gap, owned by Runtime: `discover_route_models` returns only `Vec<String>`, so the screen cannot tell a complete list from one cut short by a missing page. The route result must carry one of three outcomes: complete (every page followed, or the API proven to return everything), incomplete (with a sanitized reason), or failed (with a sanitized reason). Until Runtime provides that, the screen never labels a route complete, and a route whose pagination is unsupported or unfinished shows the incomplete state below. No static catalogue or credential may stand in for a discovered list.

## Data
Only Runtime's discovery result and the route summary fields (`provider_name`, `oauth_provider`, `credential_route`, `allows_keyless`, `has_credential_metadata`) are shown. No key, token, account, base URL or raw response body appears. Each route check is one `discover_route_models` call today; that call returns a plain list with no completeness signal (see Completeness). Discovery never runs on page open.
The Providers subscription rows keep their existing "Refresh models" action (profile level, unchanged). This section has no per-route menu.

## Open for Runtime and App
- Per-route failure keeps the generic status line ("Could not check models for this provider.") and may add one line of sanitized provider text beneath it, as docs/RUST.md requires: truncated to 300 characters and scrubbed of `sk-`, `Bearer` and `key=`. The screen only displays text Runtime or the App wrapper has already sanitized. If no sanitized text is available for a route, the generic line alone is shown. The screen never adds its own cause wording (for example "The provider did not respond."), because no public classification exists. The raw body and source are never shown.
- Scrubbing by three patterns is not a guarantee against every secret shape. Runtime should confirm its sanitizer covers the cases that reach this screen before the detail line is enabled; until then the generic line is the only failure copy.
- Do not promise a full provider catalogue until Runtime's route result reports completeness.
- App wires the existing discovery deadline and status copy (`MODEL_DISCOVERY_FAILED`, `MODEL_DISCOVERY_TIMED_OUT`) to these states, using the exact existing strings in the section notice.
