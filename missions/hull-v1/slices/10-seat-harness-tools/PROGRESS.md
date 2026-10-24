# Slice 10 progress

## Acceptance gaps

- The end-to-end real-app and `hull` proof for editing, searching, directory mapping, compaction, loop-protection stop, and visible cache hit rate has not been demonstrated.
- Required real-cheap-model coverage for model-path tests has not been recorded.
- Cross-slice Slice 04 release proof:
  - Proven: real Luna low OAuth run through `hull -p`; auth-type route-selection test passed.
  - Not proven: app streaming, takeover, typing guard, handback, and held replay. The release app cannot load the CLI-created project because its workspace root is null.

## Next
1. Loop protection and turn cap (smallest, protects unattended seats), with the stuck item in the inbox.
2. Atomic editing (`edit`, read-before-edit, `apply_patch`, undo snapshots).
3. `grep`, `glob`, `list_dir`.
4. Layered system prompt and `/context`.
5. Context compaction, then prompt caching with per-seat hit rate.
