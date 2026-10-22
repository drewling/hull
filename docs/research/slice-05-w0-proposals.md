# Slice 05 W0 proposals (design-researcher, proposed text only)

Dated 2026-10-22 UTC. These are proposed defaults for the four W0 gates that still block W1. They are not accepted decisions. main-lead owns the DECISIONS record. The frozen value contract is in the W1 subsection of `missions/hull-v1/slices/05-doing-the-work/PLAN.md`. Nothing here freezes a Rust symbol, a DTO, or a dependency version beyond what the cited sources support.

Already accepted and out of scope here: the Jiff pin and the earlier-fold, skipped-gap and resolution-error policy (DECISIONS, 2026-10-22). The native macOS scope statement (DECISIONS, 2026-10-22).

## 1. Coalescing and overlap for missed occurrences

Proposed default: at most one active occurrence per routine. After launch or resume, coalesce all missed due occurrences into one latest eligible catch-up. Record the skipped range and count. Never enqueue a replay burst.

Evidence:
- systemd timers: when a calendar timer elapses more than once while the system sleeps, "the timer will only result in a single service activation." Source: https://www.freedesktop.org/software/systemd/man/latest/systemd.timer.html (fetched 2026-10-22 and matched by text search in the fetched page body; not a full read of every paragraph).
- systemd `Persistent=` describes catch-up after the timer is activated again: the service is triggered immediately if it would have been triggered at least once while the timer was inactive. Same page.
- Kubernetes CronJob `concurrencyPolicy: Forbid` skips a new run while the previous one is still running. `Replace` cancels the running one. `Allow` is the default. Source: https://kubernetes.io/docs/concepts/workloads/controllers/cron-jobs/ (fetched 2026-10-22; the policy names are from the page body).

Decision still open for the owner: whether `Forbid` (skip the new occurrence and record it) or a visible hold (keep it pending until the active run ends) is the Hull behavior. Proposal: visible hold, because Hull's plan says a due occurrence during active work is "visibly coalesced/held," not skipped silently.

## 2. Paused interval and eligibility

Proposed default: an occurrence whose due time falls inside a paused interval is recorded as skipped with the pause reason, and is not coalesced into the catch-up. Resuming re-enables eligibility for the next future occurrence only, not for the paused range. An explicit run-now is the only way to run a paused-range occurrence, and it is recorded as run-now, not catch-up.

Evidence: Kubernetes states that suspended executions "count as missed Jobs," and that when `suspend` changes back to false, "the missed Jobs are scheduled immediately" only when no starting deadline is set. Source: https://kubernetes.io/docs/concepts/workloads/controllers/cron-jobs/ (fetched 2026-10-22). This is the opposite default to the proposal, so the owner must choose. Kubernetes' `startingDeadlineSeconds` is the cutoff that makes a late start skip. Proposal: adopt a deadline rule, so a stale catch-up past a fixed window is skipped with a record, not replayed.

Decision still open for the owner: the catch-up window length. No primary source gives Hull's value. It needs an owner choice.

## 3. Recurrence grammar and parser

Proposed default: a strict subset with a visible error for everything else. Accept:
- one-off instants, validated to an unambiguous instant;
- daily or weekly recurrence at an explicit wall-clock time in a stored IANA zone.

Reject with a visible error: sub-daily intervals, month-end or nth-weekday rules, and any cron syntax beyond the subset.

Evidence:
- RFC 5545 section 3.3.10 (RECUR) defines the rule parts. `FREQ` is required and appears once, and `UNTIL` and `COUNT` must not appear together. Source: https://www.rfc-editor.org/rfc/rfc5545.txt (plain text, checked 2026-10-22).
- RFC 5545 section 3.3.10 has two conflicting passages about a nonexistent local time: one says such instances MUST be ignored, the other reads them as an explicit DATE-TIME under section 3.3.5. The RFC does not resolve the conflict. Source: same page, section 3.3.10.
- croner 4.0.2 (MIT, optional `jiff` dependency, unyanked, crates.io checked 2026-10-22) is a candidate parser. Its docs.rs page does not state gap or fold behavior in the text I read, so the DST handling is unverified. Source: https://docs.rs/croner/4.0.2/croner/
- rrule 0.14.0 (MIT OR Apache-2.0, MSRV 1.74, unyanked, crates.io checked 2026-10-22) is a second candidate. Its rule coverage and DST behavior against the Jiff gap and fold policy were not read in this pass. Source: https://docs.rs/rrule/0.14.0/rrule/

Decision still open for the owner: whether to adopt an external parser at all, or implement only the strict subset above on the already-pinned Jiff. Proposal: the subset on Jiff, with no new parser crate. This is an inference, not a checked Jiff feature: the Jiff pin evidence covers zone lookup and gap and fold classification, not recurrence expansion. Revisit only if the subset is too small for the owner's routines.

## 4. Composer target default

Proposed default: work defaults to the project lead, through an explicit seat picker. If no authorized lead exists, the composer requires a target and explains why. It never silently chooses or creates a seat.

Evidence: the slice 05 PLAN already states this rule (W0 composer target). Source: `missions/hull-v1/slices/05-doing-the-work/PLAN.md` on origin/main. No external source applies, because this is a Hull routing policy.

Decision still open for the owner: none beyond the picker UI, which is a W4 designer item, not a W0 policy item.

## What this note does not cover

- The exact DTOs and command names (architect, the W1 subsection of `missions/hull-v1/slices/05-doing-the-work/PLAN.md`).
- The urgency enum values (W0, separate from these four gates).
- Any scheduler implementation, performance number, or notification delivery.

## Unverified items to re-check before acceptance

- croner and rrule DST handling against the Jiff gap and fold rule.
- Whether Jiff expands recurrence at all (this pass checked zone classification only).
- The full systemd and Kubernetes wording: this pass matched the key sentences in fetched page bodies, not a full read of every paragraph.
