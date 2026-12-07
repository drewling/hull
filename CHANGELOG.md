# Changelog

Each release on the [Releases page](https://github.com/drewling/hull/releases) publishes its section from this file. Write for people who use Hull: what they can now do, what works better and what was fixed.

## v0.1.0-alpha.4 (2026-12-06)

### New

- Hull chat runs as a lead on the same loop as every seat. It can list projects and their seats, read active work, message project leads and hand them work.
- More providers: Ollama, LM Studio, OpenRouter, Groq, DeepSeek, Together and Gemini work alongside OpenAI and Anthropic. Every model shows its real cost, or says it reports tokens only.
- Choose a default model, manage each provider's models in Settings and pick a saved reasoning effort from the composer.
- Attach PNG and JPEG images and named files to a message. Compatible models see the images.
- Browse a project's files beside the chat, preview local files and move through them with the arrow keys.
- MCP servers are managed app-wide in Settings, with explicit per-project imports and OAuth sign-in for Streamable HTTP servers.
- Skills: install them from trusted repositories, manage them in Settings and insert them as inline tokens from the slash menu.
- Routines can repeat monthly, start paused, and have one-off and recurring schedules edited in place.
- Away answers ordinary questions from your learned profile. The return briefing names the seat that asked each question.
- Seats share an ordered work plan that shows in the chat and on the project home.
- Settings has its own page for each area: Providers, Shortcuts, Learned and more. Learned shows how old each piece of evidence is.
- The sidebar collapses to a rail, and Hull reopens on the last screen you used.

### Improved

- Native glass on the sidebar, composer controls, dropdowns and provider buttons, with smoother motion for dialogs, disclosures and scrolling.
- Long lists (sidebar projects, Inbox, routines, work plans, the Away briefing) load more as you scroll.
- Transcripts number and highlight code blocks, show live tool activity with secrets redacted, and offer a button to jump back to the latest message.
- Provider credentials are kept in a private file in Hull's data folder instead of the Keychain, with clearer sign-in errors and a paste-the-code fallback.
- Every composer message, error or confirmation, appears as one toast, and its recovery action stays reachable from the keyboard.

### Fixed

- Hundreds of fixes across sign-in, scheduling, the Inbox, transcripts, accessibility and keyboard navigation.
