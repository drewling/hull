# Slice 03b progress

Runtime and Store implementation is in progress on PR #857. Store persists current and pending seat selections in the existing seat aggregate and applies a pending target atomically with fresh admission or at a completed turn boundary. Runtime resolves configured routes against the local registry, keeps the admitted route immutable, and exposes a shared selection facade used by normal sends and scheduler wakes. Focused coverage includes pending last-selection-wins, fresh-turn route use, unavailable HostDefault without generation side effects, exact replay after a route disappears, post-claim selection changes with bounded same-claim re-preflight and route-specific request defaults, unconfigured selections, and stale explicit-route rejection before wake claim. The CLI task-input artifact now stores exact messages plus retry mode and authored options: explicit-route retry pins its source and effective request settings, while seat-selected retry re-resolves the saved selection without mutating it. Legacy input remains inspectable and fails closed for retry when option provenance is unavailable. The forced route-change/restart cases pass 3/3, including no provider dispatch before retry and exact same-task recovery. The final Runtime gate passed strict Clippy and the full package suite: 430 library tests, 70 Runtime acceptance tests, 2 restart tests, and all remaining integration and doc targets. Store strict Clippy and package tests also pass on the reconciled schema-v38 branch, including v37-to-v38 migration coverage. App wake-consumer integration and picker work remain follow-ups, and no real-model result is claimed.

## Local credential observation follow-up

The Runtime now exposes an explicit next-admission observation for the existing model picker. It uses pending selection when present, reports local OAuth state without asserting provider acceptance, and keeps unsupported auth, unavailable routes and stale selection/configuration distinct. No network, refresh or automatic Home-mount lookup is added. At `54437cab`, the three static-state tests, strict Runtime Clippy and full Runtime package suite passed (438 library tests plus integration targets). Subsequent deterministic race regressions cover selection revisions changing away and back, pending becoming current with the same effective target, and route source replacement during local inspection; these changes still await validation. The observations are point-in-time, not atomic authorization guarantees. UI2 owns picker integration, which remains outstanding.

## Next, in order

1. **Integrate and validate the App wake consumer.** Stacked PR #859 removes the host-default gate for selected-seat wakes, passes optional fallback route/source, and avoids forwarding global default effort/token settings. Merge and run App gates on the integrated exact head.
2. **Finish the App picker.** Files: `crates/app/src/seat_view.rs`, its Runtime adapter in `runtime_data/`, and the current picker/route selection owner. Show current and pending provider/model, keyboard selection and honest unavailable/error states using the shared facade. Done check: one tiny real run finishes on the old route, next run uses the new route, both usage attributions stay correct; attach current light/dark UI evidence and obtain normal review.

## Acceptance gaps

- [x] Runtime and Store strict Clippy and full package suites on merged-main head e656ab3f.
- [ ] App wake consumer supports saved seat routes without a host default, with no global default request settings forwarded.
- [ ] App picker displays current/pending and unavailable/error states and uses the shared facade.
- [ ] One real tiny run verifies old-route completion followed by new-route admission and correct usage attribution. No approved isolated model route is currently available, so do not inspect or use owner credentials and do not claim this proof.
- [ ] Repeated picks, idle selection, invalid route, restart, and boundary/admission race have honest outcomes with no lost setting, duplicate run, or cancelled active turn.
- [ ] Human control and existing harness stops remain intact.
