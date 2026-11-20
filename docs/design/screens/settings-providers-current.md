# Settings > Providers: current list and Add provider
Job: Connect the subscription accounts Hull can sign in to, see their status, and add a provider the user chooses. Sign-in status is not proof of a working connection.
Primary action: Add provider (target, see below). Existing row actions are real.

## Ownership
The Providers row states, copy and failure messages are owned by [settings-shortcuts](settings-shortcuts.md) (Providers rows). This spec does not restate them. It adds the list layout, the approved frames, and the target flow.

## Approved now
- Disconnected: frame 64424512529, OpenAI / ChatGPT and Anthropic subscription rows.
- Connected: sample 64424513912, the connected state with Disconnect.
- Default model is information only, not a control.
- Subscription rows never show keys, endpoints or raw IDs.

## Target (not approved, not in App)
- Route entries: the proposed Runtime contract would expose every configured route in a provider route snapshot with a credential mode (ApiKey, Subscription or Keyless). The target lists the non-Subscription entries beside the OAuth rows, classified by that mode and never by provider name.
- Add provider opens a chooser (thread 55834575533, user words: "you would just have like the providers, add a provider, you select which one you were gonna add"). Choices: OpenAI, Anthropic, OpenRouter, OpenAI-compatible. Each choice opens its own setup. The chooser and list stay labelled "Provider setup · target" on the canvas.
- OpenAI-compatible setup: Server URL (HTTPS, or HTTP on localhost or 127.0.0.1 with a port; no credentials, query or fragment), optional API key, Find models (sends the entered key to that server; saves nothing), then choose a returned model and Add.
- Configured route rows and their Edit or Remove menu: target only.

Frame references (live drafts, labelled target): configured-route list with Add provider 64424560072, chooser 64424559746, setup 64424559963, detail 64424559784, remove 64424560056. Earlier references to 64424512529 as a target list are withdrawn.

## Not available today
Runtime setup, preview, add and remove types exist as an API contract (reported by App on 93f). Backend fixes are pending and App integration is not done, so no route creation, API-key entry, route edit, route removal, or per-route model list works, and no action adds an OpenAI-compatible route. Target controls must not ship until integrated and usable.

## Remaining work
- Runtime typed contracts for setup, preview, commit and remove: backend fixes, then App integration.
- Whether a discovered-model list is needed; if so, its completeness must come from Runtime, not be assumed.
