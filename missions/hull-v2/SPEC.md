---
id: OPR.99.0.18
mission: hull-v2
stage: planned
created: 2026-10-24
intent: "Extend the Hull seat harness with skills and slash commands, hooks and web search, on the shared formats so existing configs work unchanged."
depends_on: ["OPR.99.0.17"]
---

# Mission: Hull v2

## Intent

The harness features left over from the first mission. Source specs: [GOAL-V2.md](../../GOAL-V2.md), full original with links in `docs/research/harness-feature-specs-original.md`. Not started. Begins only after hull-v1 is accepted, unless Tayo says otherwise.

## Slices

| # | Slice | What |
|---|---|---|
| 01 | skills-and-commands | `SKILL.md` skills with progressive loading, Markdown slash commands, built-ins in the command palette |
| 02 | hooks | Claude-format hooks, six events, exit code 2 blocks, approval for project hooks |
| 03 | web-search | `web_search` and `web_fetch` with provider failover and safe fetching |
