# Progress: Slice 14 Deletion pass

Status: active.

- [ ] Remove protective and over-wired machinery across the product, including leases, fences, receipts, payload digests, owner generations, queues other than the accepted Runtime busy-seat message queue, held-delivery, takeover, back-compat, and similar layers users would not notice missing. Remaining work includes verifying the installed alpha.2 flow (open project, start seat, send, reply); PR #2204's seat-control generation removal is now merged.
  - [x] Area 29: offscreen capture size parsing rejects non-finite dimensions (core-qa, 2026-11-08).
- [x] Slice 14 send-path contract [Owner: core-lint-and-panics] (satisfied before PR #2250; PR #2215, [Rust CI run 42434549947](https://github.com/tayoonabule/hull/actions/runs/42434549947)): retain existing Runtime/Store APIs and caller-created work. A message sent during an active seat run waits in Runtime memory and is delivered on the next turn while the process remains running, as required by GOAL.md item 5 and the design IA. This in-memory queue is accepted alpha behavior, not a deletion target or a promise of restart durability. Store admission persists admitted user turns as transcript messages; no per-message transcript-file reader or new send API is needed. User-send control-revision and generation pins are absent; preserve human `ControlLease` pins, policy CAS, and send, draft, restart, and secret safety. [Slice 14 SPEC](SPEC.md).
  - [x] Runtime: remove the unused owner-lease duration constants; keep seat-control request/acquire/release and `ControlLease` behavior.
- [x] Runtime command results to unit (core-impl-3, PR #2208).
- [x] Provider fallback history no longer carries the unused `AttemptId`; route selection consumes only route and failure, while Runtime keeps its exact attempt-ID guards. Core generation names were audited and retained where they represent human-control leases or run provenance (core-impl-2).
- [x] Runtime host-config startup and provider-connection paths derive route settings through one `HostProviderRoutes` conversion, removing duplicate helpers (core-runtime-split, PR #2230). [Slice 14 SPEC](SPEC.md).
- [x] Runtime manual and automatic compaction append summaries through the shared transcript persistence helper, removing a duplicate wrapper (core-runtime-split). [Slice 14 SPEC](SPEC.md).
- [x] Remove dead seat-generation comparisons from shell project-event and render invalidation (core-impl-3). [Slice 14 SPEC](SPEC.md).
- [x] Completed-outcome landing (SPEC #50): removed the unused completion command ID left after receipt lookup removal; preserved outcome binding, atomic admission, dispatch tracking, and no-dispatch replay (core-impl-2, 2026-11-08).
- [x] Project Events: remove the standalone test of the private notification-tag parser; keep the parser and notification behavior. [Slice 14 SPEC](SPEC.md) (ui-impl).
