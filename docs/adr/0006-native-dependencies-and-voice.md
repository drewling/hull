---
title: Rust-owned architecture and isolated native dependencies
created_at: 2026-10-21
kind: adr
---

# ADR 0006: Rust-owned architecture and isolated native dependencies

Disposition: accepted 2026-10-21.

Accepted interpretation: Rust-owned orchestration with isolated native dependencies, per the lead's 2026-10-21 direction. REVISIT if the owner requires zero C/C++ in the dependency graph. The owner selected local sherpa-onnx with Parakeet v3, Apple SpeechAnalyzer behind the same trait, and an explicitly opted-in cloud realtime adapter. No inference benchmark is claimed.

## Context

GOAL.md says fully Rust app/harness, macOS first, and asks to begin voice research with popular Rust implementations. The existing [decision log](../../DECISIONS.md) interprets this as Rust-owned product/orchestration with thin native inference FFI behind selected local and explicitly opted-in cloud adapters. This does not turn third-party bindings into a pure-Rust engine.

[The Candle Whisper example](https://github.com/huggingface/candle/tree/12bb5d1f6350f4ea9827d9086f213feec1f0af6a/candle-examples/examples/whisper), commit 2026-10-14, and [official sherpa-onnx Rust examples](https://github.com/k2-fsa/sherpa-onnx/tree/a63f82130d91d99a23a43f346104706881b31ff/rust-api-examples), commit 2026-10-21, are complementary Rust/native candidates identified by the voice researcher. Canonical whisper-rs moved to Codeberg and sherpa-rs is deprecated. Native examples are not latency or shipping-quality evidence.

### MCP transport dependencies

The workspace manifests and `Cargo.lock` define the current RMCP, HTTP and TLS dependency graph. Native TLS dependencies are allowed under this ADR; review provenance and licences when changing that graph.

## Accepted decision

Hull-owned application, domain, harness, adapters and policies are Rust. Native OS APIs and narrowly wrapped third-party engines, including a SQLite runtime if ADR 0002 is accepted, are allowed with explicit provenance, reproducible builds and separate licence/security review. Do not replace the harness or UI architecture with a non-Rust service. A zero-native-dependencies interpretation would require revisiting store and platform choices, not just voice.

Voice ships only in slice 08. The alpha runtime uses the concrete local Parakeet adapter; introduce shared backend dispatch when another adapter is actually wired. Keep capture/resampling/VAD/inference/text insertion separate, but do not scaffold those modules or crates now. Preserve bounded audio input, cancellation, disclosure, and typed results, and measure selected engines on real supported hardware. Fix the selected paths without timebox-then-drop or backup implementation clauses. Models have separate licences/checksums/redistribution terms from engine code.

Capture is explicit push-to-talk, with visible state, cancel and editable transcript review. Capability checks/startup never start the microphone. Do not silently upload audio or silently submit transcribed text. Any future cloud adapter requires explicit configuration, authority and disclosure that audio leaves the machine. It is not an automatic response to local failure. If offline engines are unavailable, text input remains usable and voice fails clearly. Retain bounded temporary audio only as needed, and verify cleanup after cancellation/crash.

Before shipping native microphone capture, include a clear `NSMicrophoneUsageDescription` and verify the release app's signed audio-input entitlement and signing metadata. A debug-only fake source is not microphone permission or release-signing evidence.

## Alternatives and consequences

Reject interpreting a Rust wrapper as proof the entire build is Rust. Also reject banning all FFI while depending on native macOS services without acknowledging the contradiction. The chosen interpretation preserves a Rust product architecture and isolated inference adapter; adding another backend requires explicit dispatch and consent work. Packaging/model/security review remains real work. No paid service, signup or model download is authorized here.

## Acceptance

Architecture review confirms this interpretation matches GOAL.md and the recorded project decision. Slice 08 audits engine and weights separately and measures cold/warm latency, memory/energy, representative-language/noise accuracy, cancellation and denied/no-device/device-change behavior. Verify no silent cloud fallback or automatic submission and no stale temporary audio.
