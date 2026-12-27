# hull-store

The synchronous SQLite authority for all operational state, one file per data dir.

- Entry: [src/lib.rs](src/lib.rs); schema and open in [persistence.rs](src/persistence.rs) and
  [current_schema.sql](src/current_schema.sql).
- Allowed deps: `hull-core`. Runtime calls Store through `spawn_blocking`; Store never awaits.
- Commands commit state, activity and any saved message together or not at all.
- Migrations: `baseline_schema.sql` is the frozen schema 113. Every later schema change appends one SQL step to `MIGRATIONS` in persistence.rs, bumps `CURRENT_SCHEMA_VERSION` and updates `current_schema.sql`; a test checks that baseline plus steps equals the fresh schema. Open copies the database (keeping the newest three copies), applies each step in its own transaction, refuses a newer database and moves aside one older than the baseline.
- Trap: never hold a transaction over network work, and treat a tool call with no result as interrupted.
