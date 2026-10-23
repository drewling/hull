# Slice 06 source and filter audit

Date: 2026-10-23

Plan item: 06-user-model/M6b

## Decision and split

The final split is chronological by whole session lineage. Each lineage is ordered by its first decision timestamp, with the stable lineage ID as the tie-breaker. The holdout is the latest max(50, ceil(30 percent of available lineages)), capped at the available total. Training uses only earlier lineages. This is stronger evidence for learning from history to predict future owner decisions because it prevents future-to-past leakage. It supersedes the earlier 20 percent hash split. Rubric, candidate-filter and threshold tuning, including the kappa-at-least-0.6 pilot, use TRAIN rows only. Holdout rows are read once at the end for the predeclared agreement check and final scoring.

## Expanded-source extraction

The aggregate-only dry run used the archived Codex source, expanded Jcode snapshots and backups, Jcode JSONL sessions, and Claude project logs. It completed with zero Codex decompression errors. No records were written by this dry run.

| Source family | Files seen | Valid pairs before dedup | Kept pairs | Excluded pairs | Kept lineages | Holdout pairs / lineages | Train pairs / lineages |
|---|---:|---:|---:|---:|---:|---:|---:|
| Jcode snapshots and backups | 8,431 | 412 | 410 | 2 | 81 | 335 / 49 | 75 / 32 |
| Jcode JSONL sessions | 792 | 2 | 2 | 0 | 1 | 2 / 1 | 0 / 0 |
| Claude project logs | 445 | 11 | 11 | 0 | 6 | 0 / 0 | 11 / 6 |
| Codex archived sessions | 575 | 4 | 4 | 0 | 4 | 0 / 0 | 4 / 4 |
| **Total** | **10,243** | **429** | **427** | **2** | **92** | **337 / 50** | **90 / 42** |

The scan observed 28,713 typed turns, 27,621 turns without an identifiable proposal, 663 duplicate typed turns, 429 candidate pairs and 2 exact-text duplicates excluded across the split. No secret spans required redaction and no turns were dropped as unsafe. The split has 50 candidate lineages in holdout, not 50 independently scorable lineages. Labels have not been rerun under this split, so the 50 scorable-lineage bar is not yet established.

The source summary above is aggregate only. It contains no row text, row identifiers, or client names. The earlier hash-holdout counts and labels are historical and are not used as current metrics.

## Filter recall audit

A deterministic local sample of 10 dropped rows per rule was reviewed on the source machine. Only aggregate counts and paraphrased categories are recorded here.

| Drop rule sampled | Valid decision replies observed in 10 sampled drops | Finding |
|---|---:|---|
| Seat relay | 0 | All sampled items were relays, not owner replies |
| Automation and control notices | 0 | All sampled items were workflow or watchdog notices |
| System or tool path | 0 | All sampled items lacked an owner decision reply |
| Proposal validity | 1 before rule correction | One sampled item was an explicit action commitment. The proposal matcher now recognizes explicit commitments and synthetic coverage is in the extractor self-test |

This is a small diagnostic sample, not a population estimate. The observed proposal false-drop rate was 1 of 10 in that sample before correction. The other three samples had 0 of 10 observed false drops each. Broader audit may change these rates.

Earlier single-rule sensitivity counts were collected before Codex archives and expanded Jcode backups were included. They are not current-source estimates: relaxing relay added 184 rows and 29 lineages, automation added 126 rows and 19 lineages, system/tool exclusion added 172 rows and 16 lineages, and proposal validation added 6,029 rows and 721 lineages. Each number is a separate marginal relaxation, not additive. A current-source sensitivity run was attempted but exceeded its 10-minute runtime limit before producing aggregate results. These provisional scope-limited counts are the only measured per-rule sensitivity deltas available. No current-source per-rule delta is claimed. The hand-audit above found one possible false drop in 10 proposal-rule samples, which led to the explicit-commitment matcher correction.

## Metadata-only source audit and missing redaction terms

Additional local history stores were inspected by file counts, schemas and field types only. OpenCode had 8 sessions, 395 messages and 1,596 parts. Its role and ownership semantics have not been validated, so valid-pair and lineage counts are not measured. Zed had one thread database, but its record contents were not inspected and its owner-turn semantics are unverified. Two hundred fifty ambient transcript bundles were present. Their conversation field is an opaque string, so they were not extracted. Six hundred forty-two client-session files were non-JSON opaque records, so they were not extracted. Two goal-session metadata records were not interaction histories. No Pi or Cursor session stores were found in the checked local locations.

No canonical owner-approved client/person-term list or authoritative provenance/location is specified in the Slice 06 plan, Slice 06 spec, repository decisions, or owner standing orders. No term-list artifact was found by metadata audit in the local Slice 06 proof area, and the extractor reported zero loaded client terms. This missing artifact must be resolved before any model request. No model calls were made as part of this audit.

## Next gate

Complete current-source sensitivity counts. Then ensure the approved client/person-term list is available and load verification succeeds. Only then may rubric tuning and the kappa-at-least-0.6 pilot run on TRAIN rows. Do not inspect the newly assigned holdout until the final agreement check and scoring.
