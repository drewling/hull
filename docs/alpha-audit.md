# Hull first version: remaining work

This is the one list of work left before Hull's first version. `GOAL.md` defines the product, `DECISIONS.md` holds binding calls, and the live FigCraft "Hull · Product design" document (`/Users/light/Documents/Hull-design/Hull · Product design.figcraft`) is the UI spec. Finished items, old measurements and the earlier audit prose live in Git history (last full version: `b49cbe83a:docs/alpha-audit.md`). The 24 November machinery list (families B and C) was reconciled on `b49cbe83a`: each entry is done or kept because it protects GOAL behavior or an invariant below.

## Rules

1. Each item names an owner, the concrete change and a done condition. Check current main before starting; keep PRs cohesive and delete what they replace, including tests that pin removed code.
2. Remove an item when its implementation lands on main with proportionate checks. Record anything not observed (native runs, captures) in the PR as a limit; it is not a completion gate. The team may use the user's real provider accounts at any time to verify.
3. UI work follows the live FigCraft frames through shared components and the shared token vocabulary. Check a changed shared component against the component sheet once; check screens only for composition, layout and wiring. New tokens need a reusable distinction stated in the PR.
4. Route docs changes through the lead's merge-train lock. Do not push to main directly.

## Invariants that must survive every change

1. File edits and patches reject files changed since the authorized read. Mutations serialize through one synchronous mutex inside blocking store work; no mutex is held across `.await`.
2. File writes are atomic (temp file plus rename).
3. A tool call from an interrupted run, or from an attempt that already dispatched a tool, is never re-dispatched automatically.
4. Secrets never reach transcripts, logs, error text or headers.
5. File tools are unrestricted by default; the planned project-folder limit, when implemented, rejects escapes outside the selected root, including through symlinks.
6. Agent-supplied URLs and paths are sanitised and opened only on user action; browser links use HTTP(S), and default-app opening rejects executables.
7. Manual answers stay available; Away answers only while the user's Away switch is on; work starts only on explicit user acceptance; seats cannot write as another seat.

## 3. Remaining work

- **Claude sign-in · Runtime, QA:** Diagnose Keychain -25244, surface a legible error and verify sign-in and Disconnect cleanup.
- **Model refresh · Runtime, QA:** Finish #6355; refetch after sign-in, retain only provider lists and last-good cache, and verify real accounts and images.
- **Model picker · App:** Finish #6348 parts A and B; remove built-in models and show route-specific recovery.
- **Model code · Cleanup:** Simplify model code to under 700 lines without losing behavior.
- **Toast · App:** Finish #6353, including the 72 px inset test; show text without layout shift and dismiss after ~8 seconds.
- **Buttons · Cleanup:** Finish Quiet tone #6362, then make shared-control cleanup net-negative.
- **Menus and popovers · Cleanup:** Finish shared menu spacing #6356 and safe bounds #6343; preserve glass and accessible fallback.
- **Recovery · QA:** Finish #6359; keep retry available in context after toast expiry.
- **Quality ratchet · QA:** Finish #6314 and enforce non-increasing lint and oversized-file counts.
- **Backup notice · App:** Fix the stale “Previous data saved as backup” notice.
- **Shared lists · Store:** Scroll continuation and guarded Retry are implemented; left: confirm shared list parity in representative states.
- **Skill installation · Runtime, QA:** Preview and destination checks exist; left: prove the complete pinned path was presented before any write, or fail without writing.
- **Design system · FigCraft:** Finish the shared control masters and the Foundations, Atoms, Molecules and Organisms page split. Fix legacy components when touched; new masters meet the design-system lint rules.
- **Final sweep · QA, Visual Audit:** After the shared systems land, compare main states using one capture per product page per theme on the final signed build against live FigCraft. Fix only visible differences of at least 2 pt or clearly noticeable colour or ink; record evidence and unobserved actions. Do not work individual page rows before this sweep.
