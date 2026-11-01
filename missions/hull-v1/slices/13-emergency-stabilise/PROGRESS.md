# Progress: Slice 13 Emergency stabilise

Status: active. Per owner direction on 2026-11-01, items 4 and 5 remain active. Items 1 and 3 are closed from Slice 13 tracking. Former item 2 remains ordinary Slice 04 to 11 work. No slice acceptance is implied.

## Item 4: Backend size audit and trim

- Several scoped trims are complete across App, MCP, voice, provider and Runtime code. They remove duplicate adapters, state and fixtures while preserving named behavior and regression coverage.
- The largest Runtime and Store modules were ranked against GOAL requirements and protected failures. Send, persistence, recovery, project-scoped credentials and distinct adversarial coverage remain protected; no quota-driven cuts are justified.
- Continue the OpenAI SIWC lifecycle trim only where it preserves OAuth guarantees. Callback bounds, state/nonce/PKCE, ID-token checks, profile epochs, cross-process refresh locks, redaction, atomic persistence, refresh/revocation and local credential clearing still require review.
- The broader audit of hooks, skills and unused stages/types/variants is still open. Continue only where a concrete safe deletion is supported; report each removal with its code change and evidence. The roughly 30% combined-size goal is a target, not permission to weaken safety.

## Item 5: Footprint baseline

- A five-sample 1/5/20-seat run exists, but idle production CLI and active Runtime paths were measured separately. It is scoped evidence, not an accepted GOAL 13 baseline.
- Runtime can report MCP session counts by opaque session identity; the focused Runtime example exercises growth, shrink and project isolation. This does not establish the production desktop/launcher host path.
- No accepted absolute memory budget is set. The proposed 20% change remains an investigation trigger, not a pass/fail limit.

## Acceptance gaps

- Run idle and active states through one production desktop/launcher host and report MCP session/connection counts by pooling key.
- Complete isolation and 1-to-20-to-1 growth/shrink on that same path. Set memory budgets only from the comparable accepted baseline.
- Finish the broader safe Runtime/Store audit and record removals without reducing send, persistence or data-loss protection.

## Next

Start with the smallest desktop-host smoke: one fixture seat idle and active in the same host, with Runtime session counts. Expand to the full matrix only after that path works. Keep the Slice 04 U7 native app/frame workload separate.
