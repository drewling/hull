# Owned terminal transport

Runtime's [terminal module](../../crates/runtime/src/terminal.rs) implements the PTY/session facade with portable-pty. The GPUI app has no separate transcript or terminal destination in its palette. This transport is not a second harness or a separate seat screen. The approved [seat view](seat-view-ui.md) is one chat; a shell tool and human PTY input are different execution paths.

## Ownership and admission

Runtime owns the master, writer, child and tracked reader/waiter workers. A session binds project, seat, occupant generation and fresh session ID. App never receives a writable descriptor or child handle. Attaching observes an existing session and never starts a shell. Explicit start/stop commands use normal receipts and a host-registered executable/argv/root configuration, not untrusted terminal output.

Concrete start/stop inputs, output DTOs and `terminal_session`, `terminal_output`, `write_terminal_input` and `resize_terminal` signatures live in the module, not a copied SDK here. Provider-authored shell commands use the ordinary tool broker, not this human-input path.

## Input and races

The serialized writer validates Runtime epoch, lease identity/holder, project/seat, optional generation, control revision and session against effective human control. No occupant is an exact value, not a wildcard. Handback, expiry, replacement and shutdown close admission before queued input can escape under a stale lease.

Sequence plus payload digest deduplicates accepted input. Changed bytes conflict and expired sequence history rejects. Short/erroring writes report the accepted prefix as uncertain and never resend automatically. Reopen invalidates old leases/sessions and never replays keystrokes. PTY input is not a durable exactly-once transaction. IME and paste use the same gateway, not global key injection.

Input/output queues and retention have resource bounds defined in the implementation. Reject saturation before accepting bytes. Output pages retain session identity and order, with explicit retention gaps and live/ended states. PTY output is ephemeral, not the durable task transcript. Never include input/output bytes or secrets in diagnostics.

## Lifecycle and presentation

Escape sequences are untrusted bytes, not application commands, clipboard authority or permission to open URLs. Resize validates session/scope, coalesces for the same session and grants no input or process-start authority.

Generation replacement invalidates input and terminates the old owned process before a conflicting session is published. Shutdown tracks cleanup to actual completion, reaps the child and checks descendants or reports uncertainty. Detach is not process shutdown. Restart cannot recover an OS process or lease from a saved transcript.

Transport tests and native slice 04 evidence are separate forms of proof. This document neither adds acceptance gates nor claims the chat refactor or descendant-cleanup proof is complete.
