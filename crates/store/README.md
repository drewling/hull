# hull-store

The synchronous SQLite authority for all operational state, one file per data dir.

- Entry: [src/lib.rs](src/lib.rs); schema and open in [persistence.rs](src/persistence.rs) and
  [current_schema.sql](src/current_schema.sql).
- Allowed deps: `hull-core`. Runtime calls Store through `spawn_blocking`; Store never awaits.
- Commands commit state, events and any wake together or not at all.
- No migrations in alpha: a recognized mismatched Hull database is saved as a
  backup before reset; an unrecognized file is rejected.
- Trap: never hold a transaction over network work, and treat a tool call with no result as interrupted.
