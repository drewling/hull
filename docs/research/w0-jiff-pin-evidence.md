# Historical W0 Jiff check

Isolated library check performed 2026-10-22 with Rust 1.88.0. This is not Hull acceptance, a current toolchain gate, or proof that Jiff is in the current manifests. See [PROVENANCE](../PROVENANCE.md) and the current scheduling slice before changing dependencies.

- Pin tested: `jiff = 0.2.38`, default features off, `std` and `tzdb-bundle-always`; companion data pin `jiff-tzdb = 0.1.9` (IANA `2026e`). The database was explicitly bundled, with no system fallback.
- Tested unique, gap, and fold mappings for New York, Berlin, and Lord Howe; invalid civil dates/minutes and unknown zone names returned errors. Jiff accepts `Etc/Unknown` as UTC, so Hull must reject that sentinel if the product contract disallows it.
- These results came from a scratch crate. They do not establish Hull scheduler behavior, migration/revision handling, or current tzdb freshness.

Exact historical output and lock details were removed; verify the selected pin and behavior against current primary documentation and Hull tests when implementing scheduling.