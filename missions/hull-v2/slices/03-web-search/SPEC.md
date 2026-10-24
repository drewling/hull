---
id: OPR.99.0.18.3
slice: 03-web-search
mission: hull-v2
status: planned
stage: planned
created: 2026-10-24
intent: "Seats can search and fetch the web with provider failover and safe handling."
depends_on: []
---

# Slice 3: Web Search

Full requirements: section "Web Search" in [GOAL-V2.md](../../../../GOAL-V2.md). Research first and cite how Claude Code, Codex and OpenCode do it.

## Proof contract

- [ ] A seat searches, fetches a page and survives a rate-limited provider in the real app and via `hull`, fmt, clippy, test green.
- [ ] Review approved, merged to main, DECISIONS.md updated.
