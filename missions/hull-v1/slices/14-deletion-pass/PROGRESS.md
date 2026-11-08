# Progress: Slice 14 Deletion pass

Status: active.

- [ ] Remove protective and over-wired machinery across the product, including leases, fences, receipts, payload digests, owner generations, queues, held-delivery, takeover, back-compat, and similar layers users would not notice missing. Remaining work includes #2204's seat-control generation removal, the `work_lifecycle`/`work_outcome` replay cut (core-impl), converging user and agent sends on `Runtime::send_message_to_seat`, persisting busy-seat delivery [Owner: core-lint-and-panics], per-message transcript artifacts (user-send control-revision and generation pins are already absent; human `ControlLease` pins and policy CAS remain), and verifying the installed alpha.2 flow (open project, start seat, send, reply), while preserving send, draft, restart, and secret safety.
- [x] Runtime command results to unit (core-impl-3, PR #2208).
