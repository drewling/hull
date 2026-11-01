# Slice 02 report: architecture

Closed on 2026-10-21. The accepted architecture and ADRs describe the Runtime, domain, persistence and integration boundaries. Acceptance of an architecture decision is not proof of the running app or its recovery behavior. Current implementation and acceptance are in the relevant slice progress files.

The original v1 lifecycle decision allowed routines to wake seats only while Hull runs and the machine is awake, with catch-up on launch. It did not establish unattended dispatch after Quit or during sleep. See [ADR 0002](../adr/0002-file-first-durability.md).
