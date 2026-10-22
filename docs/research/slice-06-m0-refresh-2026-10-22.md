# Slice 06 M0 research refresh (design-researcher, 2026-10-22 UTC)

Read-only status report for the M0 draft. It does not change `docs/architecture/user-model.md`, which the architect owns. It adds no private data and imports nothing. No Cargo command ran.

## Status

- The M0 evidence file is on origin/main at `8f7b51e` (PR 193, merged). Its path is `docs/research/slice-06-m0-evidence.md`. It is 74 lines and contains no em dashes.
- This refresh did not re-run the broad research. It rechecked the links and the claims the file relies on.

## What this refresh checked

- The M0 file's four topics (profiles and provenance, calibration and holdout, request counting, import formats) were cited against the same sources as before. No new source was added.
- All 17 distinct URLs in the merged file were requested on 2026-10-22. 15 returned HTTP 200 on the first pass. The two that returned 404 had trailing punctuation from my extraction (`.` and a backtick). Without it, both return 200. No link in the merged file is broken.
- Two citations were corrected in PR 193 before merge: the Graphiti quotation and the 2411.02454 overconfidence direction. Both are in the merged file.
- The M0 file's Gaps section stays accurate. The ChatGPT export format is still unverified (HTTP 403). The Claude export does not name a file format. Platt and isotonic recalibration have no primary check. The Letta page text was only confirmed through its redirect.

## Remaining items for the consumer fixes

- Confirm that the draft `docs/architecture/user-model.md` does not state a numeric calibration threshold as sourced. The M0 file says no primary source gives one.
- Confirm the draft does not cite the ChatGPT export format as verified.
- Confirm the draft's Letta link uses `https://docs.letta.com/configuration/memory`, not the old path.

These are checks on the draft, not new research. I have not read the draft, because it is owned by the architect.

## Not done

- No Cargo, no private owner data, no new sources, no UI design.
- No re-check of Platt, isotonic or ChatGPT formats (they would need new primary sources, which this refresh does not add).

## Open PRs

- PR 194 (RFC 5545 conflict note): `721ae12`, CI pending.
- PR 196 (W0 proposals, not accepted): `2582e59`, CI pending.

These are separate from M0 and are not part of the user-model draft.
