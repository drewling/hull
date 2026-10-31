# Voice shared types and Transcriber contract

2026-10-23. Plan item: 08-voice/V1. Source-only consumer draft. Lead/advisor selection at 04:17: default local sherpa-onnx with Parakeet v3 after explicit consented model download, second local Apple SpeechAnalyzer behind the same trait through a thin native bridge. Owner policy at 07:33 removes the earlier timebox-and-drop clause. Both selected local backends remain implementation obligations. Opt-in cloud realtime WebSocket adapter follows the Nari reference pattern after source verification. This records product direction, not backend availability, licence clearance, benchmarks or a completed download. Shared types only, no Store audio schema and no shortcut enum in Core.

```rust
pub struct VoiceSessionId(/* existing opaque UUIDv7 convention */);
pub struct VoiceTargetId(/* existing opaque UUIDv7 convention */);
pub struct DraftRevision(/* checked nonnegative u64 */);
pub enum VoiceTarget {
    NewWork {
        project: ProjectId,
        seat: Option<SeatId>, // None pins Auto mode
        target: VoiceTargetId,
        draft_revision: DraftRevision,
    },
    Composer {
        project: ProjectId,
        seat: SeatId,
        generation: Option<Generation>,
        target: VoiceTargetId,
        draft_revision: DraftRevision,
    },
    DecisionAnswer {
        project: ProjectId,
        seat: Option<SeatId>, // None pins the human-owned Inbox input
        generation: Option<Generation>,
        target: VoiceTargetId,
        draft_revision: DraftRevision,
        decision: DecisionId,
        request_revision: DecisionRevision,
    },
}
pub struct VoiceSession {
    pub id: VoiceSessionId,
    pub target: VoiceTarget,
}
pub enum VoiceUnavailable {
    PermissionRequired, PermissionDenied, NoInputDevice,
    ModelMissing, ModelInvalid, EngineUnavailable, Unsupported,
}
pub enum VoiceFailure {
    DeviceDisconnected, CaptureFailed, LimitExceeded,
    TranscriptionFailed,
}
pub enum VoiceCapability {
    Ready,
    Unavailable(VoiceUnavailable),
}
pub enum VoiceUpdate {
    Recording { session: VoiceSessionId },
    Transcribing { session: VoiceSessionId },
    Partial { session: VoiceSessionId, text: TranscriptText },
    Draft { session: VoiceSessionId, target: VoiceTarget, text: TranscriptText },
    Cancelled { session: VoiceSessionId },
    Failed { session: VoiceSessionId, reason: VoiceFailure },
}
```

`VoiceTargetId` is an ephemeral app-owned input identity, not a persisted task or authority token. Create one per field incarnation, never recycle it for another composer. Project, optional seat selection, and generation pins are immutable for a session, including explicit Auto/no-occupant `None`. The New Work target carries the selected project and `draft.seat` value because changing Auto/seat mode does not change the ask text. Decision variant pins the exact request in addition to field content revision. All editor context fields must be checked before insertion, and request authority checked through the ordinary answer path before any later submit. A field that cannot supply this identity/revision does not support automatic insertion yet. New Work insertion is only an editable draft fence, never submission authority.

Core fields use validated constructors and accessors, not unchecked public writes. Actual signatures may use existing decision revision name exported by workflows without creating an alias revision type. Text-bearing values have redacted Debug and no Display or tracing of text. Error variants expose no device/account/path/provider response strings. No Serialize/Deserialize requirement for process-local session updates or PCM. Only add serde to a value with a real persistence/transport consumer.

## Exact Transcriber boundary

This trait belongs at the existing Runtime/platform implementation boundary, not as a new service. Core owns only values used by both app and Runtime. Engine-specific handles stay private. Rust signatures use boxed std futures to avoid a new async-trait dependency.

```rust
pub type VoiceFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;
pub enum TranscriberKind { LocalParakeet, AppleSpeechAnalyzer, CloudRealtime }
pub enum AudioDisclosure { LocalOnly, ExplicitCloudConsent }
pub struct PcmFormat { pub sample_rate_hz: u32, pub channels: u16 }
pub struct VoiceLimits {
    pub max_audio_frames: u64,
    // Max bytes derived with checked frames * channels * size_of::<i16>().
    pub max_chunk_frames: u64,
    pub max_transcript_bytes: u64,
}
pub struct TranscriptionRequest {
    pub session: VoiceSessionId,
    pub format: PcmFormat,
    pub limits: VoiceLimits,
    pub disclosure: AudioDisclosure,
    pub cancellation: VoiceCancellation,
}
pub struct PcmChunk {
    format: PcmFormat,
    // Owned interleaved signed 16-bit PCM, redacted Debug, no sample logging.
    samples: Vec<i16>,
}
pub struct TranscriptText(String); // nonempty partial/final text within byte cap, redacted Debug
pub enum TranscribeError {
    Unavailable(VoiceUnavailable), Cancelled, UnsupportedFormat,
    LimitExceeded, TransportFailed, InferenceFailed, InvalidAudio,
    ConsentRequired, ClosedSession,
}
pub struct VoiceCancellation(std::sync::Arc<std::sync::atomic::AtomicBool>);
// Clone handle. new(), cancel(), is_cancelled(), fixed/redacted Debug only.
pub trait Transcriber: Send + Sync {
    fn kind(&self) -> TranscriberKind;
    fn capability(&self) -> VoiceCapability;
    fn start(&self, request: TranscriptionRequest)
        -> VoiceFuture<'_, Result<Box<dyn TranscriptionSession>, TranscribeError>>;
}
pub trait TranscriptionSession: Send {
    fn session(&self) -> VoiceSessionId;
    fn push(&mut self, chunk: PcmChunk) -> VoiceFuture<'_, Result<(), TranscribeError>>;
    fn finish(&mut self) -> VoiceFuture<'_, Result<TranscriptText, TranscribeError>>;
    // Cancellation is through the cloned request cancellation handle.
}
```

A backend checks format, limits and disclosure before admitting a session. PcmChunk::new(format, samples) validates positive sample rate/channel count, frame alignment and checked sizes. push additionally requires exact request format and enforces both per-chunk frame limit and cumulative max_audio_frames across all pushes, with derived cumulative byte limit. All maxima are positive and arithmetic checked. Limits use u64. Convert to allocation/index usize only with checked conversions, rejecting unrepresentable sizes. Suppress empty partial updates rather than constructing empty TranscriptText. Raw PCM is shared only across this necessary inference seam, never events, Debug or Store. One push in flight per session. finish closes audio input exactly once, subsequent push/finish returns ClosedSession. VoiceCancellation is allocated by the caller and cloned before start, so cancellation remains possible during initialization, push and finish. cancel is nonblocking/idempotent and invalidates any later result, implementations check before output publication and the app independently fences session IDs. Cancellation does not promise to interrupt an uncooperative native inference call, but capture stops and its stale result cannot insert.

LocalParakeet and AppleSpeechAnalyzer require LocalOnly and reject ExplicitCloudConsent with ConsentRequired. CloudRealtime rejects LocalOnly with ConsentRequired and requires both selected cloud route and explicit audio disclosure consent at Runtime admission, never derives authorization from the enum alone. start/capability do not start a microphone. Model download/verification is a separate explicit operation, not hidden in capability or a missing-model start retry. Engine initialization must not start recording. Partial updates are optional coalesced VoiceUpdate display, final result is returned once by finish. A backend without true streaming may buffer only within frozen limits.

Local inference and model initialization execute on a dedicated tracked worker or blocking worker, never on the async/UI executor. Dropping the session cancels and releases owned capture/buffers/transport, with uninterruptible inference worker tracked until completion and its output discarded. Backend capability cache refresh occurs after explicit permission/model installation changes, not by starting capture from capability().

Error mapping: Unavailable(x) becomes VoiceCapability::Unavailable(x) before start, or the same typed unavailable state in UI if discovered during initialization. Cancelled becomes VoiceUpdate::Cancelled. LimitExceeded becomes VoiceFailure::LimitExceeded. UnsupportedFormat/InvalidAudio/ClosedSession become fixed argument/session errors without raw data. TransportFailed/InferenceFailed become VoiceFailure::TranscriptionFailed. ConsentRequired is an explicit blocked consent state, never a retry or automatic cloud fallback. Target mismatch is an app insertion-review outcome after Draft, not a voice failure.

Before any download wiring, verify the sherpa-onnx engine and exact Parakeet v3 model artefact licences, redistribution and attribution requirements. Preserve required licence notices once under docs/CONVENTIONS.md. Selection alone is not that verification or consent. Nari source verification remains research-owned.

New Work was the first app consumer of the existing macOS CPAL capture and local Transcriber boundary. The in-progress push-to-talk branch also wires Seat View and Inbox; current-head native microphone and visual acceptance remain open. Capture starts only from an explicit labeled action; Stop ends capture and begins local transcription; Cancel discards the session and fences every late result. Voice controls remain draft-only. Other target surfaces remain unsupported until separately wired. Model installation is explicit and is never hidden in capability checks or a recording retry.

Only explicit begin after the user action starts capture. Capability is a side-effect-free cached readiness read and cannot request permission or activate microphone. One active session, second begin returns Busy, no overlap. Stop means stop microphone and transcribe, never submit or inject into a PTY. Cancel terminates capture immediately and invalidates all later results for that session even if engine inference cannot be interrupted. Stop/cancel races must have deterministic terminal ownership and idempotent cancellation, stale IDs cannot affect the current session. Device loss, lost key-up/focus during a push-to-talk key gesture, and shutdown are explicit cancellation/failure paths. Losing window or app focus after the user explicitly starts a bounded recording does not cancel it: the system microphone indicator remains the privacy cue, recording remains capped at 30 seconds, and Stop or Cancel is available when Hull is active again.

The current macOS CPAL capture implementation holds at most 30 seconds of mono samples in a bounded in-memory ring buffer. A supervisor owns the active stream and pauses then drops it on the sample cap, capture error, explicit stop or session drop. Hitting the cap preserves the bounded audio for the caller and marks the result as capped; a failed stream returns a typed error and no audio.

Partial updates replace provisional display only, never accumulate edits. Draft is one final result for review. Insertion belongs to the app and checks the pinned target plus revision in one UI-state operation, preserving existing text/selection as one undoable edit. Changed target is reviewable in the original session, not inserted into whichever field now has focus. A transcript is ordinary draft text and cannot answer, accept work, change authority or dispatch by itself. Failed/cancelled sessions cannot emit a later insertable Draft.

## Bounds and ownership

PCM capture/resampler/model handles remain private to Runtime and `crates/voice` except the minimal bounded PcmChunk inference input above. No Core audio persistence, backend-specific settings, service, new crate or database. Bounded PCM duration/bytes, update channel capacity and transcript limit are frozen by the existing V0 contract. The initial New Work integration does not add model download/install behavior or invent numeric performance claims. Updates are coalesced/backpressured, no unbounded text queue. Release capture resources on all terminal paths and discard session PCM. Native microphone/permission/latency/accuracy evidence is mandatory and must not be replaced by fixture counts.

Acceptance mapping: shared identity and exact target pins, redacted typed failures, no raw PCM persistence, no implicit capture/submit, stale-session result rejection. The New Work path is the first bounded app integration; signed microphone permission, real-device behavior, local model installation, engine quality and measured insertion acceptance remain separate proof obligations.

## macOS microphone signing check

`scripts/macos/Info.plist` supplies Apple's
[`NSMicrophoneUsageDescription`](https://developer.apple.com/documentation/bundleresources/information-property-list/nsmicrophoneusagedescription)
and `scripts/macos/Hull.entitlements` grants Apple's
[`com.apple.security.device.audio-input` entitlement](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.security.device.audio-input)
to the packaged app. Sign the packaged bundle with
`scripts/sign-dev app <path-to-Hull.app>`. Before distribution, run
`codesign --verify --deep --strict <path-to-Hull.app>` and inspect its embedded
entitlements with `codesign -d --entitlements :- <path-to-Hull.app>`. Confirm the
audio-input entitlement is `true` and the app's `Contents/Info.plist` retains the
usage description. Do not add the entitlement to compiler-linked helper binaries.
