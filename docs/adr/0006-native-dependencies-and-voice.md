---
title: Rust-owned architecture and isolated native dependencies
created_at: 2026-10-21
kind: adr
---

# ADR 0006: Rust-owned architecture and isolated native dependencies

Disposition: accepted 2026-10-21.

Accepted interpretation: Rust-owned orchestration with isolated native dependencies, per the lead's 2026-10-21 direction. REVISIT if the owner requires zero C/C++ in the dependency graph. The owner selected local sherpa-onnx with Parakeet v3, Apple SpeechAnalyzer behind the same trait, and an explicitly opted-in cloud realtime adapter. No inference benchmark is claimed.

## Context

GOAL.md says fully Rust app/harness, macOS first, and asks to begin voice research with popular Rust implementations. The existing [decision log](../../DECISIONS.md) interprets this as Rust-owned product/orchestration with thin native inference FFI behind the shared Transcriber trait and the selected local and explicitly opted-in cloud adapters. This does not turn third-party bindings into a pure-Rust engine.

[The Candle Whisper example](https://github.com/huggingface/candle/tree/12bb5d1f6350f4ea9827d9086f213feec1f0af6a/candle-examples/examples/whisper), commit 2026-10-14, and [official sherpa-onnx Rust examples](https://github.com/k2-fsa/sherpa-onnx/tree/a63f82130d91d99a23a43f346104706881b31ff/rust-api-examples), commit 2026-10-21, are complementary Rust/native candidates identified by the voice researcher. Canonical whisper-rs moved to Codeberg and sherpa-rs is deprecated. Native examples are not latency or shipping-quality evidence.

### MCP transport dependency record, checked 2026-10-21

The merged MCP adapter pins `rmcp = 3.6.0` with `client`, `reqwest`,
`transport-child-process`, and `transport-streamable-http-client-reqwest`.
The workspace directly pins `reqwest = 0.13.5` with default features disabled
and `http2`, `json`, `rustls`, `stream`, and `system-proxy` enabled. The merged
`Cargo.lock` resolves the HTTP/TLS path to `hyper-rustls 0.27.10`, `rustls
0.23.46`, `tokio-rustls 0.26.6`, `rustls-platform-verifier 0.7.1`,
`rustls-native-certs 0.8.5`, `rustls-webpki 0.103.16`, `aws-lc-rs 1.18.2`,
and `aws-lc-sys 0.46.0`. This is the locked graph at the F4 follow-up base,
not a promise that every transitive package is pure Rust. The AWS-LC system
crate build is an explicit native dependency within ADR 0006's accepted
Rust-owned architecture. Recheck this inventory when changing the RMCP/reqwest
feature set or refreshing the lockfile.

The same locked graph includes `cc 1.9.0`, a build-time C compiler driver used
by native dependency build paths including AWS-LC and bundled SQLite, and
`sha2 0.11.1`, the shared Rust hashing dependency used by `hull-core` for
content hashes. `cc` is build tooling, not a runtime dependency; `sha2` is a
pure Rust workspace dependency. Recheck their versions and consumers when
refreshing the lockfile or changing the native dependency graph.

## Accepted decision

Hull-owned application, domain, harness, adapters and policies are Rust. Native OS APIs and narrowly wrapped third-party engines, including a SQLite runtime if ADR 0002 is accepted, are allowed with explicit provenance, reproducible builds and separate licence/security review. Do not replace the harness or UI architecture with a non-Rust service. A zero-native-dependencies interpretation would require revisiting store and platform choices, not just voice.

Voice ships only in slice 08. Document a Rust `Transcriber` seam over bounded audio input, cancellation, capability discovery and typed results. Keep capture/resampling/VAD/inference/text insertion separate, but do not scaffold those modules or crates now. Implement the selected backends and measure them on real supported hardware. Fix the selected paths without timebox-then-drop or backup implementation clauses. Models have separate licences/checksums/redistribution terms from engine code.

Capture is explicit push-to-talk, with visible state, cancel and editable transcript review. Capability checks/startup never start the microphone. Do not silently upload audio or silently submit transcribed text. The cloud adapter is available only with explicit configuration, authority and disclosure that audio leaves the machine. It is not an automatic response to local failure. If offline engines are unavailable, text input remains usable and voice fails clearly. Retain bounded temporary audio only as needed, and verify cleanup after cancellation/crash.

Before shipping native microphone capture, include a clear `NSMicrophoneUsageDescription` and verify the release app's signed audio-input entitlement and signing metadata. A debug-only fake source is not microphone permission or release-signing evidence.

## Alternatives and consequences

Reject interpreting a Rust wrapper as proof the entire build is Rust. Also reject banning all FFI while depending on native macOS services without acknowledging the contradiction. The chosen interpretation preserves a Rust product architecture and a replaceable inference boundary, but packaging/model/security review remains real work. No paid service, signup or model download is authorized here.

## Acceptance

Architecture review confirms this interpretation matches GOAL.md and the recorded project decision. Slice 08 audits engine and weights separately and measures cold/warm latency, memory/energy, representative-language/noise accuracy, cancellation and denied/no-device/device-change behavior. Verify no silent cloud fallback or automatic submission and no stale temporary audio. [Validation mapping](../architecture/validation.md).
