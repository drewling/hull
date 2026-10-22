# Who is on what (2026-10-22 11:55Z)

Working provider for all runtime work: OpenAI (live proof passed). Anthropic sign-in is a side track for core-impl-2 only.

| Seat | Now | Next |
|---|---|---|
| core-impl-2 | Anthropic sign-in fix (subscription authorize endpoint, status and error type in the failure reason, one re-run command). Side track, blocks nothing. | Slice 03 item 1 closeout, then U6a (terminal PTY in runtime) once U1b lands |
| core-impl | Slice 04 U1a: seat view projection and control revision in core and store | U1b: runtime seat view and control facade |
| ui-impl | U3 R10 static seat header, tab strip, control bar. Then G4 attention-only labels, Lucide icons, 12-seat fixture, wide-sidebar hide. Captures and designer grade on each PR | U2b real runtime wiring, U4 seat list and detail |
| design-architect | U0: numeric budgets, ADR0004 stable pin, ADR bodies from Proposed to Accepted | Interface checks on U1a, U1b |
| design-designer | Native grade on ui-impl PRs, U3 polish item | U7b visual review |
| core-qa | Slice 03 closeout evidence, roster probe | U7a acceptance plan for seat control and projection |
| design-researcher | OpenAI idle-timeout flake fix and Anthropic twin | Slice 05 W0 research |
| review-reviewer | Exact-head verdicts, re-judge item 1 once the evidence file lands, scope as logged in DECISIONS.md | Review U1a, U1b, UI PRs |
| main-lead | Merge, mission-status sync, DECISIONS | Slice 05 and 06 entry once 04 U4 lands |

Order by dependency: U1a, then U1b, then U4 and U6a. U6b needs U5 and U6a. Slices 05 and 06 wait for the foundation gate. Slices 07 and 08 have no plan yet.
