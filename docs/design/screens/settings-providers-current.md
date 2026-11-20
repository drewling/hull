# Settings > Providers: current list and Add provider
Job: Connect the subscription accounts Hull can sign in to, see their status, and add a provider the user chooses. Sign-in status is not proof of a working connection.
Primary action: Add provider (target, see below). Existing row actions are real.

## Approved now
The Providers page, disconnected: approved frame 64424512529, showing OpenAI / ChatGPT and Anthropic subscription rows, both "Not connected.", with Connect and Use my Claude Code login.
Connected state: approved sample 64424513912, showing "Connected. Access is checked when a request runs." with Disconnect.
- Actions present in the approved frames: Connect, Use my Claude Code login, Disconnect.
- Also in current App, not shown in the frames above: Try again, Retry (local credential lookup error), Refresh models (after a post-sign-in route-refresh failure).
- Default model is information only, not a control.
- Footer: "A saved connection is checked when a request runs."
Subscription rows never show keys, endpoints or raw IDs.

## Target (not approved, not in App)
- Route entries: the proposed Runtime contract would expose every configured route in a provider route snapshot with a credential mode (ApiKey, Subscription or Keyless). The target would list the non-Subscription entries beside the OAuth rows, classified by that mode and never by provider name. This depends on the contract, which is not yet usable.
- Add provider opens a chooser (thread 55834575533, user words: "you would just have like the providers, add a provider, you select which one you were gonna add"). Choices: OpenAI, Anthropic, OpenRouter, OpenAI-compatible. Each choice opens its own setup. The chooser and list remain labelled "Provider setup · target" on the canvas.
- OpenAI-compatible setup: Server URL (HTTPS, or HTTP on localhost or 127.0.0.1 with a port; no credentials, query or fragment), optional API key, Find models (sends the entered key to that server; saves nothing), then choose a returned model and Add.
- Configured route rows and their Edit or Remove menu: target only.

Frame references (live drafts, labelled target): configured-route list with Add provider 64424560072, chooser 64424559746, setup 64424559963, detail 64424559784, remove 64424560056. Earlier references to 64424512529 as a target list are withdrawn.

## Not available today
Runtime setup, preview, add and remove types exist as an API contract (reported by App on 93f). They are not usable: backend fixes are pending and App integration is not done. So today there is no working route creation, API-key entry, route edit, route removal, or per-route model list, and no action adds an OpenAI-compatible route. Target controls must not ship until they are integrated and usable.

## Open
- Runtime typed contracts for setup, preview, commit and remove (pending).
- Whether a discovered-model list is needed; if so, its completeness must come from Runtime, not be assumed.
- IA link: docs/design/ia.md still maps Settings to settings-shortcuts.md. Linking this spec is pending coordination with the P3-20 owner; not edited here.
- Overlap: settings-shortcuts.md repeats Providers status and refresh guidance. Reconciling that is pending the same coordination.
