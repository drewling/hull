# Test and acceptance guidance

Use the current slice SPEC/PROGRESS as the acceptance contract and `AGENTS.md` for the build workflow. This plan does not add CI, merge, or per-PR gates.

- Prefer a small test for relied-on behavior, tricky edges, data loss, recovery, or silent failure. Avoid tests that mirror trivial wrappers.
- Keep fast checks deterministic and isolated. Use fake providers for unit/failure cases; use real providers only where the slice requires it, with the authorized low-cost tiny-prompt run described in `AGENTS.md`.
- Keep real-provider evidence distinct from fixtures and simulated responses. Redact credentials and private data. Do not claim a fixture proves an external provider or effect.
- For visible UI work, use the window-only screenshot and interaction evidence required by `AGENTS.md`. Screenshots are evidence of captured states, not proof of unexercised behavior.

Current harness and V2 acceptance is defined by [GOAL](../../GOAL.md), [GOAL-V2](../../GOAL-V2.md), and their slice contracts. The footprint protocol and latest measurements are in [footprint-baseline.md](footprint-baseline.md).