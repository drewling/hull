# hull-runtime

One async facade and harness for the desktop app and headless `hull` CLI. Start at [src/lib.rs](src/lib.rs). Store operations cross a bounded blocking boundary, never a database guard held over a provider await.

| Job | Source |
| --- | --- |
| Shared configured host bootstrap | [host_config.rs](src/host_config.rs), `open_host_runtime` |
| CLI execution and binary | [cli.rs](src/cli.rs), [cli/work.rs](src/cli/work.rs), [cli/pipe.rs](src/cli/pipe.rs), [cli/seat_send.rs](src/cli/seat_send.rs), [cli/mission_history.rs](src/cli/mission_history.rs), [cli/transcript.rs](src/cli/transcript.rs), [bin/hull.rs](src/bin/hull.rs) |
| CLI argument grammar and usage | [cli/args.rs](src/cli/args.rs), re-exported by `cli` |
| Tool registration and schemas | [tools.rs](src/tools.rs), [tool_schema.rs](src/tool_schema.rs) |
| Seat control and terminal | [seat_view.rs](src/seat_view.rs), [terminal.rs](src/terminal.rs) |
| Bounded project file reads | [project_file_read.rs](src/project_file_read.rs), [project_edit.rs](src/project_edit.rs) |
| Project directory listing, display-page continuation and traversal-limit disclosure | [project_list_dir.rs](src/project_list_dir.rs) |
| Project search and skipped-file disclosures | [project_search.rs](src/project_search.rs) |
| Routines and todos | [routines.rs](src/routines.rs), [routine_scheduler.rs](src/routine_scheduler.rs), [todo.rs](src/todo.rs) |
| Authored context and extensions | [skills.rs](src/skills.rs), [skill_tool.rs](src/skill_tool.rs), [commands.rs](src/commands.rs), [hooks.rs](src/hooks.rs) |
| Runtime construction and initialization | [runtime_builder.rs](src/runtime_builder.rs) |
| Runtime project read projections and event cursor pages | [runtime_read.rs](src/runtime_read.rs), public methods remain on `Runtime` |
| Runtime error API and redacted source-cause types | [runtime_error.rs](src/runtime_error.rs), public types remain re-exported at the crate root |
| Direct Store command submission and project/input validation | [command_submission.rs](src/command_submission.rs), routed by `Runtime::submit` |
| Provider usage aggregation and observed rate-limit snapshots | [provider_usage.rs](src/provider_usage.rs), snapshot types remain re-exported at the crate root |
| Provider stream event assembly and tool-call reconstruction | [provider_stream.rs](src/provider_stream.rs), called by Runtime generation |
| Runtime admission, cancellation, and shutdown | [runtime_lifecycle.rs](src/runtime_lifecycle.rs), public methods remain on `Runtime` |
| Human-control leases, owner fencing and idle reconciliation | [runtime_control.rs](src/runtime_control.rs) |
| Startup snapshots, staged-write recovery and interrupted-run reconciliation | [startup_reconciliation.rs](src/startup_reconciliation.rs) |
| Generation payload construction and replay-compatible encoding | [generation_payload.rs](src/generation_payload.rs) |
| Generation route validation and candidate preparation | [generation_setup.rs](src/generation_setup.rs) |
| Generation replay and durable admission | [generation_admission.rs](src/generation_admission.rs) |
| Generation admission through active-run activation | [generation_activation.rs](src/generation_activation.rs) |
| Hook execution, configuration loading and audit | [hook_runtime.rs](src/hook_runtime.rs) |
| Tool authorization, backend validation, dispatch admission, execution and settlement | [tool_dispatch.rs](src/tool_dispatch.rs) |
| Runtime integration tests, hook lifecycle, wake scheduling and project file tools | [tests.rs](src/tests.rs), [tests/hooks.rs](src/tests/hooks.rs), [tests/wake_scheduling.rs](src/tests/wake_scheduling.rs), [tests/project_file_tools.rs](src/tests/project_file_tools.rs) |
| Bounded process launch, output drainage and process-group cleanup | [bounded_process.rs](src/bounded_process.rs) |
| Transcript history and durable artifact persistence | [transcript_artifacts.rs](src/transcript_artifacts.rs) |

## Run ordering

1. Validate scope, authored input and configured route. Commit the run and owner generation before provider work.
2. Persist each attempt and immutable route. Stream provisional output separately from committed history and assemble complete tool calls.
3. Persist the effect intent and admit dispatch atomically against current ownership and cancellation. MCP reaches the same boundary through its broker callback.
4. Record effect result or uncertainty before continuing generation. Completed or unknown effects are not automatically repeated after fallback or restart.
5. Commit terminal state and keyed usage. A final answer is not automatic task acceptance.

Persist cancellation before signalling tokens. Old owners cannot advance work, but already-dispatched effects retain a settlement path. A cancelled future is not proof of execution quiescence. Runtime tracks managed process groups and generation-bound input, not the app's focus state. Process-group cleanup cannot prove that an escaped `setsid` descendant has stopped, and after shutdown or a crash those descendants remain outside the recovery gate's proof.

ProjectShell root resolution and validation, Skill discovery and explicit loads, hook configuration reads and parsing, CLI route/source reads, held-message writes, routine definition reads, and Todo tool plan reads/replacements use bounded, shutdown-tracked blocking workers. Skill, hook and Todo dispatch can stop waiting on cancellation; a started worker stays shutdown-accounted until it exits. Todo Store workers also hold a counted project operation use through the synchronous Store call, so recovery cannot pass a late detached operation. Offloading CLI reads or ProjectShell root checks does not make filesystem operations interruptible. Skill registry loads preserve trusted-root precedence and byte/count limits. Held-message artifacts are written before their delivery records commit. Standalone auth CLI metadata reads/writes and browser-opening process status use awaited `spawn_blocking` calls, not the Runtime tracked pool. Cancelling the caller cannot stop already-started blocking work, and Runtime Drain does not account for these standalone calls. The synchronous auth route-reference lookup during host-route startup remains separate and is not part of this offload. Other blocking paths remain under audit; this is not a whole-Runtime cancellation claim.

Snapshots and event pages carry durable cursors. Provisional output is replaceable presentation data, not a committed event. Selection changes reject late previous-project output without deleting history. Read-only views must not wake seats. See [durability](../../docs/architecture/durability-and-events.md), [seat view](../../docs/architecture/seat-view-ui.md) and [terminal](../../docs/architecture/terminal.md) for the full contracts. Operator work reuses this harness, with planned process coordination tracked in hull-v2 slice 05.
