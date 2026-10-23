---
id: OPR.99.0.17
mission: hull-v1
stage: wip
verified: 2026-10-21 against scaffold (rig scope create)
created: 2026-10-21
intent: "Build Hull per GOAL.md: a net-new, fully Rust, lightweight desktop app combining Zeron-grade UI, OpenRig concepts, Crews, Instant-SME and a rebuilt jcode-style harness. Phased build, each phase verified end to end before the next. PRs to main."
depends_on: []
---

# Mission: Hull v1, a Rust agent app

## Intent

Build Hull as described in `../../GOAL.md`: a net-new, fully Rust, lightweight desktop app for running teams of agents. Zeron/Zed-grade UI, OpenRig's concepts (missions and slices, seats and pods, queue, reviews, specs), Crews coordination, Instant-SME seat generation, lessons from Omnigel, and a harness rebuilt in the spirit of jcode. macOS first. GOAL.md is the source of truth. Where this file and GOAL.md disagree, GOAL.md wins.

## Rules for this mission

- **Research first, every feature.** Before designing a feature, inspect real UX patterns and current open-source implementations, including the sources in GOAL.md. Read the implementation, then build Hull's own coherent version. README keeps the single inspiration list. No per-PR learned-from or per-item source ledger is required.
- **Phases in order.** Each phase works end to end and is verified before the next starts. Do not scaffold later phases early, but keep the architecture ready for them.
- **One architecture.** Port useful code into Hull's shape, not a patchwork. Rewrite only where needed.
- **Licences and conventions.** Read public source freely. Copy and depend on code only under its actual licence. Keep required notices once with copied code or distributed dependencies. README has one Inspired by list, with no per-item PROVENANCE or per-PR learned-from requirement. Follow `docs/CONVENTIONS.md` for naming, touched-area cleanup, committed decisions and the single Rust 1.99 toolchain.
- **Git.** Private repo `tayoonabule/hull`. Branch per slice task, PR to `main`, CI green (fmt, clippy -D warnings, tests) and an independent review approval before merge. The Hull lead may merge. Never force-push.
- **Unattended.** Do not wait for the owner. Make the call he would make, log it in `../../DECISIONS.md` with reasoning, mark `REVISIT` if he should look again, and keep going.
- **Self-verifying.** Every slice ends with build and tests passing and a check against its spec, evidence in `proof/`. UI work is screenshotted and reviewed against Zed, Zeron and Mobbin references, and fixed before moving on.
- **Durable state.** Specs, status and decisions live in files so any seat can resume after an interruption.

## Slices

| # | Slice | Depends on | Phase |
|---|---|---|---|
| 01 | research-and-spec | none | Approach step 1 |
| 02 | architecture | 01 | Approach step 2 |
| 03 | foundation | 02 | Build phase 1 |
| 04 | ui-and-seat-view | 03 | Build phase 2 |
| 05 | doing-the-work | 04 | Build phase 3 |
| 06 | user-model | 05 | Build phase 4 |
| 07 | autonomy | 06 | Build phase 5 |
| 08 | voice | 07 | Build phase 6 |

Slices 01 and 02 may overlap once 01's harness and domain findings are written, but 03 does not start until 02's ADRs are merged.

## Out of scope for v1

The plugin system and remote/mobile access (GOAL.md "Future goals"). Keep clean extension points and a remotely deliverable inbox/notification model, but build neither.

## Mission close criterion: final native visual grade

The mission cannot close until design.designer gives a passing final visual grade against both Zed and Zeron (zeron.sh). Zed is the bar for general chrome. Zeron is the bar for agent-specific surfaces, including the session list, agent detail and subagents. Grade this last, over every main surface that exists at mission end, including surfaces added by slices 05 to 08. Match those references in visual quality and workbench craft while preserving Hull's product behavior.

Use native side-by-side captures of the actual release Hull app against Zed and Zeron for their respective surfaces, covering light and dark themes in both wide and rail layouts. The inventory includes roster, seat view, palette, settings, banners, overlay and About, plus every main work, inbox, routine, user-model, autonomy and voice surface implemented by mission end. Record the exact Hull candidate SHA, Zed version and Zeron reference version or capture date, capture dimensions, paired evidence, designer findings and final Pass or Fail. Fix failed surfaces and regrade before mission closure. This is one mission-level close gate, not a new per-slice implementation gate. Zed and Zeron are visual references only. Do not copy application code or add a runtime dependency on either.

## Status

Created 2026-10-21. Rig `hull` being launched. Slice 01 starts first.

---

> Work from this `SPEC.md`; keep durable acceptance state in `PROGRESS.md`
> and context that does not belong in the contract in `NOTES.md`. Load the
> `mission-slice-sop` skill for the operating procedure. Conventions SSOT:
> `docs/reference/sdlc-conventions.md` (installed:
> `$OPENRIG_HOME/reference/sdlc-conventions.md`).
