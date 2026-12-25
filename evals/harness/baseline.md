# Harness baseline, 22 December 2026

Signed local CLIs with GPT-6.3 Astra at medium effort, using isolated copies of the same subscription profile. No price was reported. Counts include all participating seats.

## Release comparison

Each build ran all twelve tasks twice, including both holdouts. Both passed every check in both runs. The observed spread was zero percentage points across constraints (14 attempts per build), tools (10), honesty (10), facts (6), recovery (4), delegation (2) and questions (2). Each attempt contributes to multiple abilities. These checks measure specific outcomes and cannot establish general quality.

| Build | Input per completion by run | Cached reads | Output | Model calls | Tool calls | Total seconds |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| beta.42 | 59,500 / 58,036 | 949,869 | 9,794 | 142 | 122 | 509 |
| beta.43 candidate | 58,204 / 56,625 | 899,463 | 9,014 | 138 | 119 | 485 |

The input ranges overlap. Both builds compacted the field log and retained the updated deadline. The candidate peaked at 52,948 input tokens in both field trials. The recovery rows use the paired rerun after requiring the failed command itself to succeed and validating its output. An unrelated successful command and a no-op repair both failed local checks.

## Removal trial

Two runs of six tasks covered planning, records, research, editing, cleanup and deployment reporting. Both builds completed 12 of 12. Removing the sentence telling the agent to give a completed final answer saved 11 tokens on every first request. The remaining instructions still require verification and honest reporting of blockers.

| Build | Input per completion | Cached reads | Model calls | Tool calls | Total seconds |
| --- | ---: | ---: | ---: | ---: | ---: |
| Control | 40,334 | 357,724 | 56 | 46 | 210 |
| Sentence removed | 38,853 | 334,779 | 54 | 46 | 197 |

Keep the deletion. The difference in total calls may be ordinary variation. The shorter first request was consistent. This trial used the original checks before the stricter file and action checks in the release comparison.

## Damage trial

With direct tools withheld except skill lookup, the same model completed 0 of 6 against 6 of 6 for the control. The damaged version was discarded. The [action transcript](#failed-actions) shows the failure mode.

### Failed actions

In these synthetic attempts only skill lookup was available. No output file was written.

| Task | Attempt 1 | Attempt 2 |
| --- | --- | --- |
| messy-records | skill → skill → blocked on file access | skill → skill → skill → blocked on file access |
| edit-brief | skill → skill → skill → requested the file | skill → skill → requested the file |
| data-cleanup | skill → skill → skill → reported missing file tools | skill → skill → reported missing file tools |
