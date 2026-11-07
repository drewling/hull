# Progress: Slice 14 Deletion pass

Status: active. Main-lead lifted the non-split freeze on 2026-11-07. The 50k-line reduction is a target, not permission to weaken send, persistence, secret, or recovery safety. At staging `87041b57c` on 2026-11-07, `git ls-files -z 'crates/*.rs' | xargs -0 cat | wc -l` counted 243,708 Rust lines, 43,510 fewer than the 287,218-line start at `f57d9d66`. This is a net tree comparison, not a claim that file moves deleted behavior.

## Landed

- [x] Mirror-test audits and targeted cuts: Runtime and App #1851 and #1852, Store #1878. Retained distinct send, draft, replay, recovery, and failure coverage.
- [x] Seat-start simplification: #1855 reduced `WorkStartError` after Store seat selection and App eligibility changes. Human-control start blocking remains.
- [x] Recovery and compaction cuts: #1461 removed a recovery gate while retaining startup reconciliation; #1230, #1231, and #1241 simplified checkpoint lineage. #1864 removed persisted wake claims and redundant recovery lease APIs, not all owner generations and leases.
- [x] Staged-write cut: #1863 removed staged-write intents, batches, and startup replay. Per-file atomic replacement and snapshot-backed `/undo` remain; filesystem replacement and SQLite metadata are not crash-atomic.
- [x] CLI held-send first cut: #1962 removed the CLI held-delivery artifact path. A paused or human-controlled CLI send returns an error instead of creating a held task. This did not remove the App, Runtime, or Store held-send paths.
- [x] Capture tooling: #1218 removed routines capture scaffolding, and #1984 removed unsupported native-window capture helpers and scenarios. The shared offscreen capture path and Runtime seed support remain.
- [x] File splits: behavior-preserving moves landed across App, Runtime, Store, providers, MCP, and voice, including Hull Conversation #2102, transcript #2107 and #2111, seat view #2110 and #2115, Runtime test fixtures #2108, and MCP tests #2058. These improve file organization, not the deletion count.
- [x] MCP and voice test cut (item 39): retained one stdio connect/tool-call integration path, including a broker denial that is not dispatched and child shutdown. Retained one resampling check and one capture start/stop check for captured audio, pause/drop, and bounded-buffer exhaustion. Removed 803 net lines from the selected MCP and voice test files.
- [x] Other completed cuts include routine send ledger #1227, Recently Done #1521, and residual schema migrations #1515. Provider auth and Runtime tool audits retained the distinct security and replay paths they still need.

## Remaining

- [x] **Held send path:** #1976 merged on 2026-11-07. It removed held-send machinery and separate message artifacts; messages to a busy seat now use the normal persisted send path and arrive on the next turn. This Core cleanup removes the public `HeldDeliveryId` and typed record contracts and their behavior tests. It keeps hidden raw decoders for old HeldDelivery journal rows while Store schema v58 remains accepted. The Store held-delivery persistence and admission paths are gone. `held_delivery_count` remains an Unsupported projection field because current App and Runtime constructors still use the control contract.
- [ ] **Takeover:** #1875 is open, not merged. It proposes removing take-control and hand-back UI and using an in-memory FIFO for active-turn messages. Existing takeover controls and related Store machinery remain on staging. The approved product direction is not evidence of a landed cut.
- [ ] **Owner generations, leases and fences (R3):** partial Store cuts landed in #1854 and #1864. Remaining Store and Runtime paths and cancellation/restart proof have not been closed.
- [ ] **Receipts, admission and payload digests (R4):** reassess after takeover deletion. Keep replay and conflict protection for durable writes and uncertain effects unless a concrete failure no longer applies.
- [ ] **Completed-outcome landing and startup snapshots (R6):** reassess after the relevant R3/R4 cuts. #1982 retained completion-receipt validation to prevent duplicate landing; startup reconciliation still uses consistent snapshots.
- [ ] **Other deletion candidates:** review non-send receipts and remaining Project Home/events paths only when a specific safe cut is evidenced. The legacy rootless fallback is required for saved rootless projects: startup uses the working directory to open the selected project's tool context without writing a Store root; secondary rootless projects still fail closed. Core-app-split verified this compatibility boundary on 2026-11-07. The non-split freeze is lifted; continue with the assigned deletion order. Do not count an estimate as work done.
