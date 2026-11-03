//! Runtime-owned, bounded macOS microphone capture and local transcription.

use std::{future::Future, path::Path, sync::Arc, time::Duration};

use hull_core::{
    AudioDisclosure, PcmChunk, PcmFormat, TranscribeError, Transcriber, TranscriptionRequest,
    VoiceCancellation, VoiceLimits, VoiceSession, VoiceSessionId, VoiceTarget, VoiceUpdate,
};
use hull_voice::{CaptureOptions, CaptureSession, ParakeetModelFiles, ParakeetTranscriber};
use thiserror::Error;
use tokio::sync::Mutex;

use super::MAX_VOICE_RECORDING_DURATION;

const TRANSCRIPT_LIMIT_BYTES: u64 = 16 * 1024;
const MODEL_DIRECTORY: &str = "voice/parakeet-v3-int8";

#[derive(Debug, Error, Clone, Copy, Eq, PartialEq)]
pub enum VoiceOperationError {
    #[error("the local voice model is not installed")]
    ModelMissing,
    #[error("the local voice model is invalid or unavailable")]
    ModelUnavailable,
    #[error("microphone access is unavailable")]
    MicrophoneUnavailable,
    #[error("another voice session is already active")]
    Busy,
    #[error("the voice session is no longer active")]
    StaleSession,
    #[error("voice capture or transcription was cancelled")]
    Cancelled,
    #[error("local transcription failed")]
    TranscriptionFailed,
    #[error("voice operation is unsupported on this platform")]
    Unsupported,
    #[error("voice worker could not be joined")]
    WorkerFailed,
    #[error("Runtime is shutting down")]
    RuntimeStopping,
}

struct ActiveVoice {
    session: VoiceSession,
    cancellation: VoiceCancellation,
    phase: Phase,
}

enum Phase {
    Starting,
    Recording(CaptureSession),
    Transcribing,
}

pub(crate) struct VoiceRuntime {
    model_files: ParakeetModelFiles,
    transcriber: Mutex<Option<Arc<ParakeetTranscriber>>>,
    active: Mutex<Option<ActiveVoice>>,
}

impl VoiceRuntime {
    pub(crate) fn new(data_root: &Path) -> Self {
        let directory = data_root.join(MODEL_DIRECTORY);
        Self {
            model_files: ParakeetModelFiles::new(
                directory.join("encoder.int8.onnx"),
                directory.join("decoder.int8.onnx"),
                directory.join("joiner.int8.onnx"),
                directory.join("tokens.txt"),
            ),
            transcriber: Mutex::new(None),
            active: Mutex::new(None),
        }
    }

    pub(crate) fn model_assets_present(&self) -> bool {
        self.model_files.assets_present()
    }

    pub(crate) async fn begin(
        &self,
        target: VoiceTarget,
        cancellation: VoiceCancellation,
    ) -> Result<VoiceSessionId, VoiceOperationError> {
        if cancellation.is_cancelled() {
            return Err(VoiceOperationError::Cancelled);
        }
        let session = VoiceSession::new(target);
        {
            let mut active = self.active.lock().await;
            if active.is_some() {
                return Err(VoiceOperationError::Busy);
            }
            *active = Some(ActiveVoice {
                session: session.clone(),
                cancellation: cancellation.clone(),
                phase: Phase::Starting,
            });
        }

        let capture = prepare_then_start(
            cancellation.clone(),
            async { self.load_transcriber().await.map(|_| ()) },
            {
                let cancellation = cancellation.clone();
                move || {
                    CaptureSession::start_cancellable(
                        CaptureOptions::with_max_duration(MAX_VOICE_RECORDING_DURATION),
                        cancellation,
                    )
                    .map_err(map_capture_error)
                }
            },
        )
        .await;
        let capture = match capture {
            Ok(capture) => capture,
            Err(error) => {
                self.clear_if_current(session.id()).await;
                return Err(error);
            }
        };

        let mut active = self.active.lock().await;
        let Some(current) = active.as_mut().filter(|current| {
            current.session.id() == session.id() && !current.cancellation.is_cancelled()
        }) else {
            if active
                .as_ref()
                .is_some_and(|current| current.session.id() == session.id())
            {
                *active = None;
            }
            drop(active);
            let _ = tokio::task::spawn_blocking(move || drop(capture)).await;
            return Err(VoiceOperationError::Cancelled);
        };
        current.phase = Phase::Recording(capture);
        drop(active);
        Ok(session.id())
    }

    pub(crate) async fn stop(
        &self,
        session_id: VoiceSessionId,
    ) -> Result<VoiceUpdate, VoiceOperationError> {
        let (session, cancellation, capture) = {
            let mut active = self.active.lock().await;
            let Some(current) = active
                .as_mut()
                .filter(|current| current.session.id() == session_id)
            else {
                return Err(VoiceOperationError::StaleSession);
            };
            let phase = std::mem::replace(&mut current.phase, Phase::Transcribing);
            let Phase::Recording(capture) = phase else {
                current.phase = phase;
                return Err(VoiceOperationError::Busy);
            };
            (
                current.session.clone(),
                current.cancellation.clone(),
                capture,
            )
        };

        let audio = match tokio::task::spawn_blocking(move || capture.stop()).await {
            Ok(Ok(audio)) => audio,
            Ok(Err(error)) => {
                self.clear_if_current(session_id).await;
                return Err(map_capture_error(error));
            }
            Err(_) => {
                self.clear_if_current(session_id).await;
                return Err(VoiceOperationError::WorkerFailed);
            }
        };
        let reached_duration_limit = audio.reached_duration_limit();
        if cancellation.is_cancelled() {
            self.clear_if_current(session_id).await;
            return Err(VoiceOperationError::Cancelled);
        }
        #[allow(clippy::cast_possible_truncation)]
        // Samples are clamped to [-1, 1] before i16 quantization.
        let samples = audio
            .samples()
            .iter()
            .map(|sample| (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16)
            .collect::<Vec<_>>();
        let format = PcmFormat::new(audio.sample_rate_hz(), 1)
            .map_err(|_| VoiceOperationError::TranscriptionFailed)?;
        let limits = voice_limits_for_duration(MAX_VOICE_RECORDING_DURATION, format)?;
        let request = TranscriptionRequest::new(
            session.id(),
            format,
            limits,
            AudioDisclosure::LocalOnly,
            cancellation.clone(),
        );
        let result = async {
            let transcriber = self.load_transcriber().await?;
            let mut transcription = transcriber
                .start(request)
                .await
                .map_err(map_transcribe_error)?;
            transcription
                .push(PcmChunk::new(format, samples).map_err(map_transcribe_error)?)
                .await
                .map_err(map_transcribe_error)?;
            transcription.finish().await.map_err(map_transcribe_error)
        }
        .await;

        let mut active = self.active.lock().await;
        let is_current = active
            .as_ref()
            .is_some_and(|current| current.session.id() == session_id);
        if !is_current {
            return Err(VoiceOperationError::Cancelled);
        }
        if cancellation.is_cancelled() {
            *active = None;
            return Err(VoiceOperationError::Cancelled);
        }
        *active = None;
        drop(active);
        let text = result?;
        Ok(VoiceUpdate::Draft {
            session: session.id(),
            target: session.target().clone(),
            text,
            reached_duration_limit,
        })
    }

    pub(crate) async fn cancel(
        &self,
        session_id: VoiceSessionId,
    ) -> Result<(), VoiceOperationError> {
        let active_voice = {
            let mut active = self.active.lock().await;
            let Some(current) = active
                .as_ref()
                .filter(|current| current.session.id() == session_id)
            else {
                return Err(VoiceOperationError::StaleSession);
            };
            current.cancellation.cancel();
            active.take()
        };
        if let Some(ActiveVoice {
            phase: Phase::Recording(capture),
            ..
        }) = active_voice
        {
            tokio::task::spawn_blocking(move || capture.cancel())
                .await
                .map_err(|_| VoiceOperationError::WorkerFailed)?;
        }
        Ok(())
    }

    pub(crate) async fn cancel_active(&self) {
        let active_voice = {
            let mut active = self.active.lock().await;
            if let Some(current) = active.as_ref() {
                current.cancellation.cancel();
            }
            active.take()
        };
        if let Some(ActiveVoice {
            phase: Phase::Recording(capture),
            ..
        }) = active_voice
        {
            let _ = tokio::task::spawn_blocking(move || capture.cancel()).await;
        }
    }

    async fn clear_if_current(&self, session_id: VoiceSessionId) {
        let mut active = self.active.lock().await;
        if active
            .as_ref()
            .is_some_and(|current| current.session.id() == session_id)
        {
            *active = None;
        }
    }

    async fn load_transcriber(&self) -> Result<Arc<ParakeetTranscriber>, VoiceOperationError> {
        let mut loaded = self.transcriber.lock().await;
        if let Some(transcriber) = loaded.as_ref() {
            return Ok(Arc::clone(transcriber));
        }
        let files = self.model_files.clone();
        let transcriber = ParakeetTranscriber::load(files, 2)
            .await
            .map_err(map_transcribe_error)?;
        let transcriber = Arc::new(transcriber);
        *loaded = Some(Arc::clone(&transcriber));
        Ok(transcriber)
    }
}

fn voice_limits_for_duration(
    duration: Duration,
    format: PcmFormat,
) -> Result<VoiceLimits, VoiceOperationError> {
    let max_audio_frames = duration
        .as_nanos()
        .checked_mul(u128::from(format.sample_rate_hz()))
        .map(|frames| frames / 1_000_000_000)
        .and_then(|frames| u64::try_from(frames).ok())
        .filter(|frames| *frames > 0)
        .ok_or(VoiceOperationError::TranscriptionFailed)?;

    VoiceLimits::new(max_audio_frames, max_audio_frames, TRANSCRIPT_LIMIT_BYTES)
        .map_err(|_| VoiceOperationError::TranscriptionFailed)
}

impl super::Runtime {
    /// Checks whether all local voice model assets are present without loading the model.
    ///
    /// # Errors
    /// Returns [`VoiceOperationError::RuntimeStopping`] if Runtime is shutting down.
    pub fn voice_model_assets_present(&self) -> Result<bool, VoiceOperationError> {
        let _operation = self
            .begin_public_operation()
            .map_err(|_| VoiceOperationError::RuntimeStopping)?;
        Ok(self.inner.voice.model_assets_present())
    }

    /// Starts a bounded microphone session after the app's explicit Record action.
    ///
    /// `cancellation` lets the caller cancel while local model loading or microphone startup is
    /// pending. Runtime checks after preparation, then `CaptureSession` atomically arbitrates
    /// cancellation against input-stream startup. If startup admission wins first, cancellation
    /// still discards the capture and fences any transcript result.
    ///
    /// # Errors
    /// Returns `ModelMissing` or another safe availability error before requesting microphone
    /// access, `Busy` if another session is active, or a typed capture/worker error.
    pub async fn begin_voice_capture(
        &self,
        target: VoiceTarget,
        cancellation: VoiceCancellation,
    ) -> Result<VoiceSessionId, VoiceOperationError> {
        let _operation = self
            .begin_public_operation()
            .map_err(|_| VoiceOperationError::RuntimeStopping)?;
        self.inner.voice.begin(target, cancellation).await
    }

    /// Stops capture and returns the transcript as a draft update. It never submits work.
    ///
    /// # Errors
    /// Returns `StaleSession` for an inactive ID, `Busy` for a non-recording session, or a typed
    /// capture/transcription error. Audio and transcript remain process-local.
    pub async fn stop_voice_capture(
        &self,
        session: VoiceSessionId,
    ) -> Result<VoiceUpdate, VoiceOperationError> {
        let _operation = self
            .begin_public_operation()
            .map_err(|_| VoiceOperationError::RuntimeStopping)?;
        self.inner.voice.stop(session).await
    }

    /// Cancels capture or fences an in-flight transcription without producing a draft.
    ///
    /// # Errors
    /// Returns `StaleSession` for an inactive ID or `WorkerFailed` if capture teardown cannot join.
    pub async fn cancel_voice_capture(
        &self,
        session: VoiceSessionId,
    ) -> Result<(), VoiceOperationError> {
        self.inner.voice.cancel(session).await
    }
}

fn map_capture_error(error: hull_voice::CaptureError) -> VoiceOperationError {
    match error {
        hull_voice::CaptureError::Cancelled => VoiceOperationError::Cancelled,
        hull_voice::CaptureError::NoInputDevice
        | hull_voice::CaptureError::PermissionDenied
        | hull_voice::CaptureError::UnsupportedFormat
        | hull_voice::CaptureError::DeviceUnavailable
        | hull_voice::CaptureError::LimitExceeded
        | hull_voice::CaptureError::InvalidLimit
        | hull_voice::CaptureError::AllocationFailed
        | hull_voice::CaptureError::Failed => VoiceOperationError::MicrophoneUnavailable,
    }
}

async fn prepare_then_start<P, S, T>(
    cancellation: VoiceCancellation,
    prepare: P,
    start: S,
) -> Result<T, VoiceOperationError>
where
    P: Future<Output = Result<(), VoiceOperationError>> + Send,
    S: FnOnce() -> Result<T, VoiceOperationError> + Send + 'static,
    T: Send + 'static,
{
    prepare.await?;
    if cancellation.is_cancelled() {
        return Err(VoiceOperationError::Cancelled);
    }
    tokio::task::spawn_blocking(move || {
        if cancellation.is_cancelled() {
            return Err(VoiceOperationError::Cancelled);
        }
        start()
    })
    .await
    .map_err(|_| VoiceOperationError::WorkerFailed)?
}

fn map_transcribe_error(error: TranscribeError) -> VoiceOperationError {
    match error {
        TranscribeError::Unavailable(hull_core::VoiceUnavailable::ModelMissing) => {
            VoiceOperationError::ModelMissing
        }
        TranscribeError::Unavailable(_) => VoiceOperationError::ModelUnavailable,
        TranscribeError::Cancelled => VoiceOperationError::Cancelled,
        TranscribeError::UnsupportedFormat
        | TranscribeError::LimitExceeded
        | TranscribeError::TransportFailed
        | TranscribeError::InferenceFailed
        | TranscribeError::InvalidAudio
        | TranscribeError::ConsentRequired
        | TranscribeError::ClosedSession => VoiceOperationError::TranscriptionFailed,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use tokio::sync::oneshot;

    use super::*;

    #[test]
    fn transcription_budget_matches_selected_capture_duration() {
        let format = PcmFormat::new(16_000, 1).expect("valid PCM format");
        let limits = voice_limits_for_duration(MAX_VOICE_RECORDING_DURATION, format)
            .expect("selected capture duration has a representable frame budget");

        assert_eq!(limits.max_audio_frames(), 960_000);
        assert_eq!(limits.max_chunk_frames(), 960_000);

        let alternate_format = PcmFormat::new(48_000, 1).expect("valid PCM format");
        let alternate_limits =
            voice_limits_for_duration(MAX_VOICE_RECORDING_DURATION, alternate_format)
                .expect("selected capture duration has a representable frame budget");
        assert_eq!(alternate_limits.max_audio_frames(), 2_880_000);
    }

    #[test]
    fn transcription_budget_rejects_unrepresentable_durations() {
        assert_eq!(
            voice_limits_for_duration(Duration::ZERO, PcmFormat::new(16_000, 1).unwrap()),
            Err(VoiceOperationError::TranscriptionFailed)
        );
        assert_eq!(
            voice_limits_for_duration(Duration::MAX, PcmFormat::new(16_000, 1).unwrap()),
            Err(VoiceOperationError::TranscriptionFailed)
        );
    }

    #[tokio::test]
    async fn cancellation_during_model_load_prevents_capture_start() {
        let cancellation = VoiceCancellation::new();
        let (loading_tx, loading_rx) = oneshot::channel();
        let (continue_tx, continue_rx) = oneshot::channel();
        let capture_started = Arc::new(AtomicBool::new(false));
        let capture_started_by_start = Arc::clone(&capture_started);
        let operation = prepare_then_start(
            cancellation.clone(),
            async move {
                let _ = loading_tx.send(());
                let _ = continue_rx.await;
                Ok(())
            },
            move || {
                capture_started_by_start.store(true, Ordering::Release);
                Ok(())
            },
        );
        let operation = tokio::spawn(operation);

        let _ = loading_rx.await;
        cancellation.cancel();
        let _ = continue_tx.send(());

        assert_eq!(
            operation.await.unwrap(),
            Err(VoiceOperationError::Cancelled)
        );
        assert!(!capture_started.load(Ordering::Acquire));
    }
}
