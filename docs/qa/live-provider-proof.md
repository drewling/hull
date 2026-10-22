# Live provider proof

Date: 2026-10-22

## Method

A local `hull-runtime` example built the real Runtime and provider adapters, submitted one short generation, and allowed the registered `project_file_write` tool to create `proof.txt` inside a temporary project directory. The example reports only provider, model, elapsed milliseconds, usage tokens, expected tool-result verification, and an estimated USD cost. No credential data, authorization headers, or response content was printed.

Both providers were called using the local Jcode OAuth sources. OpenAI used the ChatGPT/Codex Responses endpoint with the `gpt-6-astra` model, top-level instructions, `store: false`, and streaming enabled. Anthropic used the Jcode Anthropic OAuth source and `claude-sonnet-4-5`.

## Results

| Provider | Model | Latency | Input tokens | Output tokens | Tool result OK | Estimated cost (USD) |
| --- | --- | ---: | ---: | ---: | :---: | ---: |
| Anthropic | `claude-sonnet-4-5` | 4253 ms | 1465 | 131 | Yes | $0.00636000 |
| OpenAI | `gpt-6-astra` | 6106 ms | 484 | 68 | Yes | $0.00824000 |

The cost estimate applies standard public API token rates to reported input and output token counts, without cache discounts or cache-write surcharges. These OAuth subscription calls are not metered API-key charges, so the estimate is a comparable API list-price estimate, not a statement of the user's subscription bill.

Pricing references checked 2026-10-22:

- Anthropic, [Introducing Claude Sonnet 4.5](https://www.anthropic.com/news/claude-sonnet-4-5), standard pricing stated as $3 per million input tokens and $15 per million output tokens.
- OpenAI, [GPT-6 Astra model page](https://developers.openai.com/api/docs/models/gpt-6-astra), standard API rates of $10 per million input tokens and $50 per million output tokens.

## Stream fixture and diagnostic note

The first live Anthropic attempt returned `Provider(Protocol)` after receiving an HTTP success response. After consulting Jcode's Anthropic stream implementation, the next diagnostic run captured only SSE event type names. It observed `ping` keepalives among normal `message_start`, `content_block_*`, and message completion events, with no failing event shape. That run completed the Runtime tool call successfully. The earlier protocol failure did not reproduce. A local fixture now places a `ping` keepalive between the message start and tool block, protecting the observed event sequence.

The runtime example and provider tests are run with Cargo jobs set to 4 and the shared build lock.
