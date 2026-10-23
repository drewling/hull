# Slice 06 M0 evidence (design-researcher)

Checked 2026-10-22 UTC. Read-only research input for the lead's M0 task. It does not change `docs/architecture/user-model.md`, does not design UI, does not import private data and does not freeze any type, threshold or policy.

Baseline: `docs/research/user-model.md` on main (2026-10-21). Its links were re-checked on 2026-10-22. One moved: the Letta memory page now lives at `https://docs.letta.com/configuration/memory` (the old `/letta-code/memory` path returns 308 to it). The other baseline links returned 200.

## 1. Compact replacement profiles and provenance

- LangMem documents a profile as a single document that "represents the current state" and says "when new information arrives, it updates the existing document rather than creating a new one." Source: https://langchain-ai.github.io/langmem/concepts/conceptual_guide/
- LangMem's profile guide sets `enable_inserts=False` so the profile updates in place, and shows a second conversation changing an existing field. Source: https://langchain-ai.github.io/langmem/guides/manage_user_profile/
- Graphiti's README at the baseline commit says that when information changes, older facts are invalidated instead of deleted, and that each fact carries a validity window. Source: https://github.com/getzep/graphiti/blob/8e320f880e7d169a907dbf2a7ac4188586c03b55/README.md
- ATOM (arXiv 2510.22590, submitted 2025-10-26, revised 2026-01-24) reports a Graphiti pitfall: Graphiti "does not allow for observation time modeling" and so uses observation time as the validity start, which "can induce errors" when the real validity is unknown. Source: https://arxiv.org/abs/2510.22590 (checked from the search extract of the full text, not a read of the whole paper)

What this means for Hull: a replacement profile must keep the observation time separate from any validity claim. A belief must not gain a validity window it was never given. This is a finding against a single temporal field, not against Graphiti as a whole.

Unresolved: whether Hull's profile is one document or sections. The baseline already flags this as a slice 02/06 type decision.

## 2. Holdout evaluation and calibration

- Guo et al., "On Calibration of Modern Neural Networks" (arXiv 1706.04599, submitted 2017-06-14): the abstract says modern networks "are poorly calibrated," and that post-processing calibration methods exist. Source: https://arxiv.org/abs/1706.04599
- Expected Calibration Error is a binned gap, usually with 10 bins, and it depends on the bin choice and the sample count. The binned formula appears in https://arxiv.org/pdf/2503.02863 and an expectation form in https://arxiv.org/pdf/2412.14737. Neither is a benchmark for Hull's domain.
- A calibration threshold such as ECE below 0.05 appears only in a vendor blog post (https://futureagi.com/blog/evaluating-llm-confidence-uncertainty-2026/). It has no primary source here, so it is not evidence for a Hull threshold.
- Temperature scaling is tuned on a held-out validation set that must be separate from the training and test sets, and it does not change the argmax. Source: https://apxml.com/courses/fine-tuning-adapting-large-language-models/chapter-6-evaluation-analysis-fine-tuned-models/model-calibration-assessment (secondary course page. The Guo et al. paper above is the primary source for the method.) Platt and isotonic recalibration were not checked in a primary source in this pass.

Pitfalls to carry into the plan:
- A small held-out set makes ECE bins unstable. Report the bin counts with the score.
- Verbalized LLM confidence can be miscalibrated in either direction for a given model. One graph-based calibration paper reports that, for its verbalized baseline, the 80 to 90 percent bins sat below their empirical accuracy, which it reads as overestimation. Source: https://arxiv.org/abs/2411.02454 (checked from the search snippet and abstract, not the full paper. Treat the bin figure as unverified until the full text is read.)
- Calibrate on decisions the user did not see when the model proposed them, not only on decisions it already learned from. Temporal holdouts are needed to avoid leakage (already in the baseline).

Go/no-go threshold for automatic answers is set by the accepted decision D8 (DECISIONS.md, 2026-10-22): the holdout must show the model right on at least 95 percent of at-or-above-threshold items, it must beat both baselines, and the owner must turn it on. No external primary source gives this number. It is a Hull decision, not a research finding.

## 3. Conservative request counting

Both providers document several limits that apply at once, so a counter must check every dimension.

- Anthropic measures the Messages API in requests per minute (RPM), input tokens per minute (ITPM) and output tokens per minute (OTPM), per model class. A 429 names which limit was exceeded. Source: https://docs.anthropic.com/en/api/rate-limits
- Anthropic says that for most Claude models only uncached input tokens count toward ITPM, and that `max_tokens` does not factor into OTPM because output is counted as it is produced. Source: https://docs.anthropic.com/en/api/rate-limits
- OpenAI lists RPM, RPD, TPM, TPD and others. It warns that a request can exhaust RPM with very few tokens, and says the rate limit is estimated as the maximum of `max_tokens` and the input character count. Source: https://platform.openai.com/docs/guides/rate-limits

Conservative rule for Hull (a proposal, not a provider fact): count each request against RPM, count all input tokens, cached or not, against TPM and ITPM until the account's usage shows otherwise, and estimate output with the larger of `max_tokens` and the expected reply size. Take the strictest dimension. Count failed and retried requests.

Unresolved: which provider limits apply to each account tier, since the pages describe tiers that change. Record the tier and the limit values with the observation date at implementation time.

## 4. Selected local import formats

- Slack: exports are JSON. The ZIP has `channels.json`, `users.json` and per-day message files in channel folders. The export contains file links back to the workspace, not the files. Scope depends on the plan: the help article lists public-channel-only exports, and all-channel exports (including private channels and DMs) for workspaces that are approved for the self-serve tool on Business+. Sources: https://slack.com/help/articles/220556107-How-to-read-Slack-data-exports and https://slack.com/help/articles/201658943-Export-your-workspace-data
- Claude: the account export includes conversation and account data, is delivered by email, and comes from Settings > Privacy on Free, Pro and Max plans. The page does not name a file format, so no format claim is made here. Source: https://support.claude.com/en/articles/9450526-how-can-i-export-my-claude-data
- ChatGPT: the help page (`help.openai.com`, article 7260999) returned HTTP 403 to the research client, so no format claim is verified. Re-check in a browser before relying on it.

Hull implication: import formats are a manifest-and-preview problem, not a parser problem. The baseline already requires an explicit manifest with source identity, date, permissions and dedup key. Slack's file links must be treated as references, not content. No private data was read.

Unresolved: whether to support Slack JSON first, given its export scope limits, and whether the ChatGPT and Claude formats are documented well enough to support without a sample file.

## Gaps and not verified

- The Hull holdout threshold is the accepted D8 value (95 percent at or above threshold, beat both baselines). No external primary source supplies it.
- The ChatGPT export format is not verified (403).
- The Claude export file format is not named on its help page.
- The Letta memory page content was confirmed only by its redirect and HTTP 200. Its text was not read in this pass.
- The Mobbin links in the baseline were not checked in this pass.

## Sources

- LangMem concepts: https://langchain-ai.github.io/langmem/concepts/conceptual_guide/
- LangMem profile guide: https://langchain-ai.github.io/langmem/guides/manage_user_profile/
- Graphiti README: https://github.com/getzep/graphiti/blob/8e320f880e7d169a907dbf2a7ac4188586c03b55/README.md
- ATOM arXiv: https://arxiv.org/abs/2510.22590
- Guo et al. arXiv: https://arxiv.org/abs/1706.04599
- Anthropic rate limits: https://docs.anthropic.com/en/api/rate-limits
- OpenAI rate limits: https://platform.openai.com/docs/guides/rate-limits
- Slack export format: https://slack.com/help/articles/220556107-How-to-read-Slack-data-exports
- Slack export scope: https://slack.com/help/articles/201658943-Export-your-workspace-data
- Claude export: https://support.claude.com/en/articles/9450526-how-can-i-export-my-claude-data
- Letta memory (moved): https://docs.letta.com/configuration/memory
