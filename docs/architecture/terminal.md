# U6a owned terminal transport contract

2026-10-23. Plan item: 04-ui-and-seat-view/U6a. Runtime source design for reviewer gate. This adds real PTY transport to the accepted U1c control protocol, not a second harness or GPUI-owned process.

## Ownership and selected implementation

core.impl-2 exclusively owns `crates/runtime/src/terminal.rs`, Runtime integration and Runtime terminal tests after its prior assigned Runtime work. ui.impl owns `crates/app/src/terminal.rs` for U6b and receives only facade DTOs. core.impl integrates dependency/lock changes serially. No shell.rs split is part of this assignment.

Use portable-pty behind the private Runtime terminal module. Its official 0.9.0 API supplies master resize, a reader clone, single writer acquisition and owned child termination/wait handles. Source inspected 2026-10-23: https://docs.rs/portable-pty/0.9.0/portable_pty/trait.MasterPty.html and https://docs.rs/portable-pty/0.9.0/src/portable_pty/lib.rs.html. These establish transport APIs, not Hull cleanup correctness or current licence clearance. Dependency owner verifies the latest stable release and required licence notice before integration. Runtime retains the master, one writer, child handle and reader worker. GPUI never receives a file descriptor, process handle, shell command launcher or writable transport.

The PTY belongs to an explicit project/seat/occupant generation and fresh TerminalSessionId. Opening the view observes an existing session and never spawns a shell. Starting a terminal is an explicit authenticated User operation on that seat, admitted through Runtime authority and effect bookkeeping. It uses a host-configured executable/argv and canonical project working directory, not model-provided arbitrary shell text. Existing provider-generated tools still go through the sole effect broker. The terminal is a human-operated surface, not a replacement agent engine.

## Minimal facade

Reuse canonical `ControlLease` unchanged. New session/cursor IDs follow existing opaque checked ID conventions.

```rust
pub struct TerminalSize { pub rows: u16, pub columns: u16 }
pub enum TerminalInputOutcome {
    Written { accepted_bytes: usize },
    Duplicate,
    Uncertain { accepted_bytes: usize },
}
pub struct StartTerminalInput {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub seat: SeatId,
    pub expected_generation: Option<Generation>,
    pub expected_control_revision: u64,
    pub actor: Actor,
    pub configuration: ContentHash,
    pub size: TerminalSize,
}
pub struct StopTerminalInput {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub seat: SeatId,
    pub session: TerminalSessionId,
    pub expected_generation: Option<Generation>,
    pub expected_control_revision: u64,
    pub actor: Actor,
}
pub struct TerminalCursor { pub session: TerminalSessionId, pub after_sequence: u64 }
pub struct TerminalOutputPage {
    pub session: TerminalSessionId,
    pub chunks: Vec<TerminalOutputChunk>,
    pub next: TerminalCursor,
    pub gap: bool,
    pub ended: bool,
}
pub struct TerminalOutputChunk { pub sequence: u64, pub bytes: Vec<u8> }
async fn terminal_output(&self, project: ProjectId, seat: SeatId,
    cursor: TerminalCursor, max_bytes: usize)
    -> Result<TerminalOutputPage, RuntimeError>;
async fn write_terminal_input(&self, lease: &ControlLease,
    session: TerminalSessionId, input_sequence: u64, bytes: Vec<u8>)
    -> Result<TerminalInputOutcome, RuntimeError>;
async fn resize_terminal(&self, project: ProjectId, seat: SeatId,
    session: TerminalSessionId, size: TerminalSize)
    -> Result<(), RuntimeError>;
```

Start/stop use existing RuntimeCommand variants `StartTerminal(StartTerminalInput)` and `StopTerminal(StopTerminalInput)` with ordinary receipt semantics. A read-only `terminal_session(project, seat)` returns the optional current session ID, first retained output cursor and live/ended state for initial attachment. The configuration hash resolves a host-owned immutable executable/argv/root registration, not caller text. Stop records exit or uncertain cleanup and invalidates session input before signaling the child. A view attach/detach is not child start/stop.

## Input gateway and races

`write_terminal_input` is the sole writer. Validate lease Runtime epoch, token digest, caller holder, project/seat/current optional generation/control revision, session ownership and effective HumanControlled state. None is an exact no-occupant value, not a wildcard. Validate immediately at the serialized writer boundary, not only when enqueuing UI input. Handback, expiry, generation replacement and shutdown close input admission and drain or reject queued writes before releasing control. No automatic message may share this writer while a human lease is active.

Input is capped at 64 KiB per operation with a bounded 16-operation queue. Reject saturation before accepting ownership of bytes. IME commits and paste are explicit input bytes under the same lease, never global key injection. No input bytes, shell text or terminal output in diagnostic Debug/tracing/events. Bracketed paste is terminal-emulator behavior, not permission to bypass the gateway.

Use monotonically increasing input_sequence per session/lease. Return `Written { accepted_bytes }`, `Duplicate`, or `Uncertain { accepted_bytes }` as typed TerminalInputOutcome. Cache the last 64 sequence/payload digests and outcomes in process memory: exact duplicate returns prior outcome, changed bytes conflict, older sequences outside the cache reject. PTY writes are not transactional. A short write or error after some bytes is Uncertain, never silently resend the suffix or whole operation. Reopen never replays keystrokes and invalidates old leases/sessions. No durable exactly-once terminal input claim.

## Output, resize and lifecycle

One tracked blocking reader owns PTY output and assigns contiguous u64 chunk sequences, checked for overflow. Retain a bounded 4 MiB ring, chunks at most 16 KiB, page request 1..256 KiB. A cursor older than retention returns gap=true and the earliest retained boundary, never pretends complete history. Cross-session cursors reject. Empty live output differs from ended output. Terminal output is ephemeral and not the durable task transcript or a claim that an operation succeeded.

The view renders bytes through its terminal emulator. Never treat terminal escape sequences as trusted application commands, clipboard writes, URL opens or consent. Those require explicit local user action. Resize accepts 1..1000 rows/columns, coalesces to the latest pending size for the same session and validates observation/project authority. Resize does not grant input, start a process or clear a hold. Pixel dimensions remain private to platform rendering.

Runtime tracks reader/writer/waiter workers until actual completion. Detach leaves the child running only while its owning Runtime session is alive. Generation replacement invalidates input and closes/terminates the old owned PTY before a new session is published. Restart does not attach to an unknown PID or resurrect a lease. Shutdown closes admission, stops the owned child/process group according to verified platform semantics, closes descriptors and reaps the child. Killing one PID is not evidence all descendants exited. If cleanup cannot establish termination, report uncertainty and withhold conflicting replacement rather than claim drained.

## Acceptance mapping

| Requirement | Real path and failure observation |
|---|---|
| Owned PTY | Real macOS child echoes input and reports terminal size through public Runtime, not a pipe mock. Attach observes only, resize changes real child size. |
| Protected input | No lease/stale epoch/wrong holder/generation/session/expired lease and race with handback all produce zero child bytes. Read-only view cannot obtain writer. |
| Output bounds | Real high-volume child exceeds retention, ordered chunks and explicit gap survive slow views; cross-session cursor and oversize page reject. |
| Input uncertainty | Inject a short/erroring transport at the actual writer seam, report accepted prefix/uncertain without retry. Real duplicate input sequence writes once. |
| Lifetime | Exit, generation replacement, shutdown and subprocess crash leave no falsely reusable lease/session. Reap owned child and verify descendant cleanup or explicit uncertainty. |
| Native U6b | Actual app IME/paste/copy/focus, control banner, resize and read-only observation through the same facade. Native evidence remains separate from transport tests. |

No PTY process, package or native terminal acceptance was exercised in this docs PR. Selected dependency integration and executable public/native acceptance remain implementation obligations, not permission for a raw input escape.
