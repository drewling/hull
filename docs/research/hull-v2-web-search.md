# Web search: Claude Code and jcode

Checked 2026-10-25. Both expose search to the model as a tool, but provider choice and result transport differ.

## Calling, configuration and results

| System | Call and provider | Configuration and result shape |
| --- | --- | --- |
| Claude Code | The model can call built-in `WebSearch`; users can also ask for current web research in natural language. Claude Code documents no user-selectable search backend for this tool. `WebFetch` opens a chosen URL separately. | Tool use is controlled by settings permission rules (`WebSearch` as a whole). Search returns web results for the model to synthesize; the final answer should identify/cite sources, and fetched pages can be read with `WebFetch`. |
| jcode | The model calls `websearch` with `query`, optional `num_results` and `engine`; it can also use provider-native search when supported. Local engines are DuckDuckGo, Bing, SearXNG and a custom JSON endpoint. | `~/.jcode/config.toml` `[websearch]` selects the engine, ordered fallbacks, native-search preference/domain restrictions and provider settings. Text output lists engine attribution plus numbered title, URL and snippet. Custom JSON maps result-array/title/URL/snippet with JSON Pointers. `webfetch` is separate. |

## Citation and operational implications

- Jcode's local result format preserves source URLs for the model but is not a formal citation object. Provider-native search may return provider-managed citations. Hull should preserve provider/source attribution through tool result and final answer instead of assuming that numbered links alone guarantee citation.
- Jcode defaults to 8 results, capped at 20. Empty and failed local searches try configured fallbacks; provider-native is preferred by default where supported. Custom requests can use environment-backed headers; credentials should not go in URLs. Local HTTP JSON results are title, URL, snippet.
- Claude Code's docs expose `WebSearch` as a built-in permission-controlled tool and describe its behavior separately from `WebFetch`; do not assume its provider/config contract matches Jcode's local adapter.

## Sources

- Claude Code, [Tools reference: WebSearch and WebFetch](https://code.claude.com/docs/en/tools-reference#websearch-tool-behavior), checked 2026-10-25; [permissions](https://code.claude.com/docs/en/permissions#tool-specific-permission-rules).
- jcode, [`websearch.rs`](https://github.com/1jehuang/jcode/blob/7b7e4ec7714641e43c188ad8b84ded73b95266f7/crates/jcode-app-core/src/tool/websearch.rs), [`web_search.rs`](https://github.com/1jehuang/jcode/blob/7b7e4ec7714641e43c188ad8b84ded73b95266f7/crates/jcode-config-types/src/web_search.rs), and [`custom-web-search.md`](https://github.com/1jehuang/jcode/blob/7b7e4ec7714641e43c188ad8b84ded73b95266f7/docs/custom-web-search.md), pinned at `7b7e4ec7714641e43c188ad8b84ded73b95266f7`.
- Hull, [`missions/hull-v2/slices/03-web-search/SPEC.md`](../../missions/hull-v2/slices/03-web-search/SPEC.md) and [`GOAL-V2.md`](../../GOAL-V2.md#03-web-search-and-fetch).
