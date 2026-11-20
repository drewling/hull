# Settings > Providers: current list and Add provider
Job: Connect the subscription accounts Hull can sign in to, see their status, and add a provider the user chooses. Sign-in status is not proof of a working connection.
Primary action: Add provider (target, see below). Existing row actions are real.

## Approved now
The Providers page (approved frames: Settings / Providers, and Settings / Providers · connected sample) shows two subscription rows: OpenAI / ChatGPT and Anthropic.
- Status: "Not connected." or "Connected. Access is checked when a request runs."
- Actions: Connect or Try again, Use my Claude Code login (signed-out Anthropic), Disconnect (saved profile), Retry (local credential lookup error), Refresh models (only after a post-sign-in route-refresh failure).
- Default model is information only, not a control.
- Footer: "A saved connection is checked when a request runs."
Subscription rows never show keys, endpoints or raw IDs.

## Target (not approved, not in App)
- Add provider opens a chooser (thread 55834575533, user words: "you would just have like the providers, add a provider, you select which one you were gonna add"). Choices: OpenAI, Anthropic, OpenRouter, OpenAI-compatible. Each choice opens its own setup. The chooser and list remain labelled "Provider setup · target" on the canvas.
- OpenAI-compatible setup: Server URL (HTTPS, or HTTP on localhost or 127.0.0.1 with a port; no credentials, query or fragment), optional API key, Find models (sends the entered key to that server; saves nothing), then choose a returned model and Add.
- Configured route rows and their Edit or Remove menu: target only.

Frame references (live drafts, labelled target): chooser 64424559746, setup 64424559963, detail 64424559784, remove 64424560056. Node 64424512529: App reports it as the approved Settings / Providers subscription frame (OpenAI and Anthropic); FigCraft earlier used the same id for a target list with configured-route rows. Unresolved: confirm with FigCraft which it is; until then no configured-route list is approved.

## Not available today
Runtime setup, preview, add and remove types exist as an API contract (reported by App on 93f). They are not usable: backend fixes and review are pending, and App integration is not done. So today there is no working route creation, API-key entry, route edit, route removal, or per-route model list, and no action adds an OpenAI-compatible route. Ship none of the target controls until the contract is reviewed, integrated and usable.

## Open
- Runtime typed contracts for setup, preview, commit and remove (pending).
- Whether a discovered-model list is needed; if so, its completeness must come from Runtime, not be assumed.
