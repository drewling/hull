# Historical W0 Jiff pin evidence (design-researcher, 2026-10-22)

Historical scratch-crate evidence retained for library selection. The run used Rust 1.88.0 before Hull adopted its single supported Rust 1.99 policy; it is not a current MSRV claim or project gate.

## Pin and toolchain
- Toolchain: `cargo 1.88.0 (873a06493 2025-05-10)`, `rustc 1.88.0 (6b00bc388 2025-06-23)`
- Dependency line: `jiff = { version = "=0.2.38", default-features = false, features = ["std", "tzdb-bundle-always"] }`
- Companion pin, used only to read the bundled version: `jiff-tzdb = "=0.1.9"`
- Resolved features (`cargo tree -e features -i jiff`): `alloc`, `std`, `tzdb-bundle-always`. No `default` features.
- Historical command: `cargo +1.88.0 run --quiet -j 4`, under the former directory-based lock convention. Current local Cargo serialization uses `docs/scripts/cargo-gate` and a kernel advisory lock.

## Lock pins (Cargo.lock)
- jiff 0.2.38
- jiff-core 0.1.1
- jiff-static 0.2.38
- jiff-tzdb 0.1.9

## Licence and MSRV
- jiff 0.2.38: `Unlicense OR MIT`, rust-version 1.70
- jiff-tzdb 0.1.9: `Unlicense OR MIT`, rust-version 1.70
- Historical toolchain used for this isolated library run: 1.88.0. It predates Hull's Rust 1.99 support policy and is not a current project gate.

## tzdb source and version strategy
- Bundled, not system. `TimeZoneDatabase::bundled()` is used explicitly. No TZDIR and no system fallback.
- Bundled IANA revision (`jiff_tzdb::VERSION`): `2026e`.
- `TimeZoneDatabase::none()` is a `const fn`. Named-zone lookup on it errors, as shown below.

## Results (run2.out, Rust 1.88.0)
```
db is_definitively_empty=false
NY normal 2026-06-01T12:00: Unambiguous { offset: -04:00:00 }
NY gap 2026-03-08T02:30: Gap { before: -05:00:00, after: -04:00:00 }
NY fold 2026-11-01T01:30: Fold { before: -04:00:00, after: -05:00:00 }
Berlin gap 2026-03-29T02:30: Gap { before: 01:00:00, after: 02:00:00 }
Berlin fold 2026-10-25T02:30: Fold { before: 02:00:00, after: 01:00:00 }
Lord_Howe gap 2026-10-04T02:15: Gap { before: 10:30:00, after: 11:00:00 }
Lord_Howe fold 2026-04-05T01:45: Fold { before: 11:00:00, after: 10:30:00 }
UTC normal: Unambiguous { offset: 00:00:00 }
invalid zone Not/AZone: Err("failed to find time zone `Not/AZone` in time zone database")
Etc/Unknown: Ok("ok offset=Unambiguous { offset: 00:00:00 }")
bundled IANA VERSION: Some("2026e")
none() NY: Err("failed to find time zone `America/New_York` since there is no time zone database configured")
invalid civil 2026-02-30: Err("parameter 'day' for `2026-02` is invalid, must be in range `1..=28`")
invalid civil 2026-03-08T02:61: Err("parameter 'minute' is not in the required range of 0..=59")
```

## Findings against the architect's requirements
- Gap and fold classification matches the requested cases: NY, Berlin, and Australia/Lord_Howe with its 30 minute shift.
- An invalid IANA name returns an error. The lookup does not fall back to UTC.
- `db.none()` named-zone lookup fails, as requested.
- Mismatch: `Etc/Unknown` is accepted and resolves to UTC offset 0. jiff does not reject it, so Hull must reject it before lookup.
- Invalid civil input (day 30 in February, minute 61) is rejected at construction.
- Gap and fold results come from the explicit `Gap` and `Fold` variants, not from offset inference.
- Scope: this is a scratch check. No product code or product tests were added.
