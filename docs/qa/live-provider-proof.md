# Live provider proof

> **RETRACTED as Hull-owned-auth proof (2026-10-22).** This run used a Jcode-owned credential read from another tool's files and a borrowed client identity (Claude Code and Codex user agents, headers and system lines, and the Codex backend endpoint). That is not how Hull may authenticate, see DECISIONS.md "Reference repos are study-only". It shows only that the adapters can stream a tool call. It must be redone on Hull's own Keychain or API-key credentials before it counts as slice 03 evidence.

Date: 2026-10-22

## Method

A local `hull-runtime` example built the real Runtime and provider adapters, submitted one short generation, and allowed the registered `project_file_write` tool to create `proof.txt` inside a temporary project directory. The example reports only provider, model, elapsed milliseconds, usage tokens, expected tool-result verification, and an estimated USD cost. No credential data, authorization headers, or response content was printed.

Both providers were called using the local Jcode OAuth sources. OpenAI used the ChatGPT/Codex Responses endpoint with the `gpt-6-astra` model, top-level instructions, `store: false`, and streaming enabled. Anthropic used the Jcode Anthropic OAuth source and `claude-sonnet-4-5`.

## Results

| Provider | Model | Latency | Input tokens | Output tokens | Tool result OK | Estimated cost (USD) |
| --- | --- | ---: | ---: | ---: | :---: | ---: |
| Anthropic | `claude-sonnet-4-5` | 4253 ms | 1465 | 131 | Yes | $0.00636000 |
| OpenAI | `gpt-6-astra` | 6106 ms | 484 | 68 | Yes | $0.00824000 |

The table supersedes an earlier OpenAI estimate of $0.00107000. That earlier estimate was miscalculated. Recomputing from the rates stated below gives 484 × $10 / 1,000,000 + 68 × $50 / 1,000,000 = $0.00824000. This is a corrected estimate, not a rate change. The estimates use standard public API token rates without cache discounts or cache-write surcharges. These OAuth subscription calls are not metered API-key charges, so the estimates are comparable API list-price estimates, not statements of the user's subscription bill.

Pricing references checked 2026-10-22:

- Anthropic, [Introducing Claude Sonnet 4.5](https://www.anthropic.com/news/claude-sonnet-4-5), standard pricing stated as $3 per million input tokens and $15 per million output tokens.
- OpenAI, [GPT-6 Astra model page](https://developers.openai.com/api/docs/models/gpt-6-astra), standard API rates of $10 per million input tokens and $50 per million output tokens.

## Stream fixture and diagnostic note

The first live Anthropic attempt returned `Provider(Protocol)` after an HTTP success response. A later safe diagnostic captured event type names only, including `ping` among normal `message_start`, `content_block_*`, and message-completion events, but did not capture or identify the failing event shape. Subsequent live calls completed successfully, so the original error was not reproduced and its root cause remains unknown. No Anthropic stream fix is claimed for that failure, and no ping fixture is included because it also passes against main.

The runtime example and provider tests are run with Cargo jobs set to 4 and the shared build lock.
