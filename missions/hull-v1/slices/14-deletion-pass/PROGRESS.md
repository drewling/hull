# Progress: Slice 14 Deletion pass

Status: active.

- [ ] Remove protective and over-wired machinery across the product, including leases, fences, receipts, payload digests, owner generations, queues, held-delivery, takeover, back-compat, and similar layers users would not notice missing. Remaining work includes #2204's seat-control generation removal, the `work_lifecycle`/`work_outcome` replay cut (core-impl), and verifying the installed alpha.2 flow (open project, start seat, send, reply). Slice 14 send-path audit [Owner: core-lint-and-panics]: retain existing Runtime/Store APIs and caller-created work. Store admission persists admitted user turns as transcript messages, with no per-message transcript-file reader left. Messages waiting in Runtime's busy-seat queue remain in memory until Generate admission and are not yet Store-durable; keep the persisted-send goal open without adding a new API or persistence machinery. User-send control-revision and generation pins are absent; preserve human `ControlLease` pins, policy CAS, and send, draft, restart, and secret safety.
- [x] Runtime command results to unit (core-impl-3, PR #2208).
