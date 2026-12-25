# Settings > Providers: current list and Add provider
Job: Connect the subscription accounts Hull can sign in to, see their status, and add a provider the user chooses. Sign-in status is not proof of a working connection.
Primary action: Add provider. Existing subscription row actions remain available.

## Ownership
The Providers row states, copy and failure messages are owned by [settings-shortcuts](settings-shortcuts.md) (Providers rows). This spec adds the list layout and provider setup flow.

## Approved now
- Disconnected: frame 64424512529, OpenAI / ChatGPT and Anthropic subscription rows.
- Connected: the row opens the account's page, which has Disconnect above its models.
- Default model is selected from the available configured models.
- Subscription rows never show keys, endpoints or raw IDs.

## Provider routes
The page follows [Settings](settings.md): Add provider on the title line, accounts first under "Connected", then "New seats" ([layout](settings.md#providers)). A saved provider reads "API key saved" or "Endpoint saved", with "· Default" when it is. The interface never says "route".
- Saved routes appear beside subscription rows with their credential mode and default status; expand a route to manage its models.
- Choosing a newly discovered model from More models opens its provider and focuses its checkbox. Only checking the box enables it. Keep the current default and seat selection.
- Add provider opens a chooser for OpenAI, Anthropic, OpenRouter and OpenAI-compatible. Each opens its own setup.
- OpenAI-compatible setup takes a Server URL (HTTPS, or HTTP on localhost or 127.0.0.1 with a port; no credentials, query or fragment) and an optional API key. Find models sends the key to that server but saves nothing. Choose a returned model, then Add provider to commit. Cancel discards the entered key.
- Model list completeness comes from Runtime, never an assumption. Provider setup saves plainly and offers one explicit Retry on failure.
- Edit and Remove provider frames are reference-only, not current product controls.

Frame references: chooser 64424559746, compatible entry 64424559963, compatible preview 128849048748. Remove 64424560056 is reference-only.
