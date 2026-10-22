# Slice 05 W0 research inputs

Checked 2026-10-22 UTC. Research input for the architect's W0 decision work and main.lead's DECISIONS entries. The approved W1 value contract is in the W1 subsection of `missions/hull-v1/slices/05-doing-the-work/PLAN.md`. This note does not freeze any DTO, command, or policy. Nothing here was built or benchmarked.

## 1. Local-time mapping (DST gap and fold)

- chrono's `LocalResult` has three variants: a single result, an ambiguous pair for a fold (earliest and latest), and `None` for a gap. Source: chrono `offset::MappedLocalTime` docs, https://docs.rs/chrono/latest/chrono/offset/type.MappedLocalTime.html (fetched 2026-10-22, full page).
- `None` also covers resolution failures such as missing timezone data or an OS API error. So `None` alone cannot tell a DST gap from an error. Same source.
- On wasm with `Local`, chrono returns only `Single`: a fold resolves to the earliest time and a gap resolves to a time as if no transition happened. A wasm target therefore cannot detect a gap or fold through this type. Same source (fetched 2026-10-22, full page).
- chrono's issue tracker, issue 1448 (status OPEN when checked 2026-10-22), describes the same problem: `LocalResult::None` cannot tell a gap from a platform error. Its text is a proposal for a richer type, not a settled chrono behaviour. https://github.com/chronotope/chrono/issues/1448
- Language runtimes disagree on which occurrence wins in a fold. An apache/arrow-rs issue (11037, status CLOSED when checked 2026-10-22) is about casting named-zone timestamps that fail on DST transitions. Its body compares fold choices across ecosystems: it says the SQL engines it lists pick the later occurrence, while Java `ZonedDateTime.of` and Python `zoneinfo` with `fold=0` pick the earlier one. This is the issue author's comparison, not a primary spec. https://github.com/apache/arrow-rs/issues/11037

Implication for W0: W0 must name the fold rule explicitly. It must also map `None` to two states: a gap (skip with visible history) and a resolution error (visible error, never a silent skip).

## 2. Timezone database and parser version

- chrono-tz builds its zone table from the IANA database with a build script. Source: https://github.com/chronotope/chrono-tz
- chrono-tz exposes the database version it was built with (`IANA_TZDB_VERSION`). Source: https://docs.rs/chrono-tz
- The chrono-tz GitHub release page is the only place I found a TZDB note by version, and it is not the source for the 0.10.4 value. See the crate-level reading below. https://github.com/chronotope/chrono-tz/releases
- crates.io reports chrono-tz 0.10.4 as the current stable version (checked 2026-10-22). W0 still records the TZDB version of the chosen release before pinning.

chrono-tz 0.10.4 embeds TZDB 2025b. Read from the published crate on 2026-10-22: `src/prebuilt/directory.rs` sets `IANA_TZDB_VERSION = "2025b"`, and the bundled `tz/NEWS` top entry is release 2025b (2025-03-22). W0 still owns the pin decision. Checked 2026-10-22 on crates.io: chrono 0.4.45 (MIT OR Apache-2.0, rust_version 1.62.0, not yanked) and chrono-tz 0.10.4 (MIT OR Apache-2.0, rust_version 1.65, not yanked). Storing the TZDB version with each occurrence is still required, because picking a crate does not by itself protect past occurrences from later tzdata changes.

## 3. Recurrence grammar

- The routines research names tokio-cron-scheduler as an option, with timezone-aware constructors. It does not select a grammar. See `docs/research/routines-scheduling.md`.
- The primary grammar reference is RFC 5545 section 3.3.10 (RECUR). Its rule parts are unordered, `FREQ` is required and may appear only once, and `UNTIL` and `COUNT` must not appear together. Source: https://datatracker.ietf.org/doc/html/rfc5545
- Section 3.3.10 of RFC 5545 contains two passages that conflict for a recurrence instance in a nonexistent local time. One passage says such instances "MUST be ignored and MUST NOT be counted as part of the recurrence set." A later passage in the same section says a computed local start time that does not exist, or occurs more than once, is interpreted as an explicit DATE-TIME under section 3.3.5. Section 3.3.5 then gives the first-occurrence rule for repeats and the pre-gap offset rule for gaps. The RFC does not resolve the conflict. W0 must choose and record one behavior explicitly. Hull's accepted policy (skip a proven gap with visible history, never shift the time) is a Hull choice, not either RFC rule. Source: https://www.rfc-editor.org/rfc/rfc5545.txt (plain text, checked 2026-10-22. Both passages are in section 3.3.10.).
- The plan forbids an ad hoc cron parser. RFC 5545 is a candidate grammar, not a mandate: Hull can accept a strict subset (for example daily or weekly with an explicit wall time, and one-off instants) and reject the rest with a visible error. That subset is still a proposal for W0 to freeze.
- Cron grammars are out of scope for this note because the plan asks for the smallest supported form, not a cron dialect. W0 still needs to name the parser crate, its version, and its MSRV before selection.

## 4. Conflicts and limits

- The routines research cites Goose's scheduler persistence as JSON. That is a non-transactional file write, so it cannot serve as Hull's durability contract. SQLite stays the authority, as the plan requires.
- chrono's wasm `Local` path returns a single result for ambiguous and gap times. Native macOS builds are unaffected. Any wasm test harness would see different results.

## 5. Decisions W0 must record before W1

- Fold rule: earlier or later occurrence for a recurring wall time, shown in the preview.
- Gap rule: skip with visible history, as the plan proposes.
- Resolution-error rule: visible error, never a skipped run.
- Coalescing and overlap for missed occurrences. The plan proposes one latest catch-up with a recorded skip count.
- Paused-interval handling and when resume re-enables eligibility.
- Parser and TZDB version pin, with MSRV and licence checked.
- The minimal supported recurrence grammar.

Owners: design.architect drafts, main.lead records in DECISIONS. This note supplies inputs only.

## 6. Not covered

- Notification policy and urgency enum beyond the plan's own text. Section 7 lists the sourced inputs only.
- Mobbin reinspection for W4, which the plan requires before styling.

## 7. Notifications and urgency (inputs only, not a policy)

Sources checked 2026-10-22 against `origin/main`:

- GOAL.md asks for push notifications for the decision inbox later, and asks that the inbox and notifications be designed so a remote delivery can be added without building mobile access now. Source: `GOAL.md`, the "Remote access from my phone" item.
- The slice 05 SPEC asks for inbox and notifications that can support remote delivery later. Source: `missions/hull-v1/slices/05-doing-the-work/SPEC.md`, item 4.
- `docs/research/decision-inbox.md` says waiting items sort by explicit urgency or blocking impact, then oldest first. It says a selected row stays selected when new items arrive. It also says domain events stay transport-neutral so a later mobile notification can carry a decision ID.
- The slice 05 PLAN lists `urgency` as a field of `DecisionRequest`, and makes W0's urgency and notification policies a W1 merge gate that needs an accepted, linked DECISIONS commit. Source: `missions/hull-v1/slices/05-doing-the-work/PLAN.md`, the DecisionRequest row and the W1 merge gate.

What the sources do not settle, and what W0 must record before W1:

- The urgency enum: its values, their order, and whether urgency and blocking impact are one field or two. No source defines values.
- Which urgency levels, if any, may create a local notification, and whether that is ever allowed while the app is closed. ADR 0002 limits execution to a running, awake coordinator, so no notification can be sent from a stopped app.
- Notification de-duplication and coalescing, and whether a notification is tied to a decision ID, a revision, or both.
- Who owns the policy record: the architect drafts it, and main.lead accepts it in DECISIONS.md.

Nothing in this section freezes a value. It only names the decisions the W0 owners must make.

## 8. Gap-detection adapter candidates (checked 2026-10-22, not chosen)

PR 175 requires the selected resolver to supply transition evidence, because chrono's bare `None` does not prove a gap. Two candidates expose that evidence. Neither is selected here, and neither has been run on a named zone.

- `jiff` 0.2.38 (Unlicense OR MIT, rust_version 1.70, not yanked, checked on crates.io). Its `AmbiguousOffset` documentation names fold and gap cases. It defines a gap as a civil time that is skipped, and a fold as a repeated civil time, and it reports the offset before and after each transition. Source: https://docs.rs/jiff/0.2.38/jiff/tz/enum.AmbiguousOffset.html
- `tz-rs` 0.7.3 (MIT OR Apache-2.0, rust_version 1.85, not yanked, checked on crates.io). Its `DateTime::find` returns `unique()` as `None` for a time skipped by a forward transition, and the crate documentation includes that case. Source: https://docs.rs/tz-rs/0.7.3/tz/

Observed in a scratch crate (not in the repo), 2026-10-22, system tzdb at /usr/share/zoneinfo/America/New_York, jiff =0.2.38 and tz-rs =0.7.3 pinned:

- Gap, 2026-03-08 02:30 local: jiff reports `Gap { before: -05:00, after: -04:00 }`. tz-rs gives `unique = None` with earliest -18000 s and latest -14400 s.
- Fold, 2026-11-01 01:30 local: jiff reports `Fold { before: -04:00, after: -05:00 }`, so the earlier instant is EDT. tz-rs gives `unique = None` with earliest -14400 s and latest -18000 s.
- Normal, 2026-06-01 12:00 local: jiff reports `Unambiguous { offset: -04:00 }`. tz-rs gives `unique = Some(-14400)`.

What this shows: jiff labels gap and fold explicitly. tz-rs returns `None` for both gap and fold from `unique`, so a caller must use the earliest and latest offsets to tell them apart.

Still open for W0: choosing one candidate, and confirming the remaining cases (invalid zone, DST transitions in other zones) before the dependency is frozen at W1. A W0 test is required by PR 175's acceptance text. This section is research input only and does not select an adapter.
