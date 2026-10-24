use std::{fmt, path::PathBuf, sync::Arc};

use hull_core::{
    AudioDisclosure, PcmChunk, PcmFormat, TranscribeError, Transcriber, TranscriberKind,
    TranscriptText, TranscriptionRequest, TranscriptionSession, VoiceCancellation, VoiceFuture,
    VoiceLimits, VoiceUnavailable,
};
use sherpa_onnx::{OfflineRecognizer, OfflineRecognizerConfig, OfflineTransducerModelConfig};

#[cfg(target_os = "macos")]
mod capture;

#[cfg(target_os = "macos")]
pub use capture::{CaptureError, CaptureSession, CapturedAudio};

const MODEL_SAMPLE_RATE_HZ: u32 = 16_000;

/// Paths to user-provided Parakeet transducer assets. This type never downloads models.
#[derive(Clone)]
pub struct ParakeetModelFiles {
    encoder: PathBuf,
    decoder: PathBuf,
    joiner: PathBuf,
    tokens: PathBuf,
}

impl ParakeetModelFiles {
    #[must_use]
    pub fn new(
        encoder: impl Into<PathBuf>,
        decoder: impl Into<PathBuf>,
        joiner: impl Into<PathBuf>,
        tokens: impl Into<PathBuf>,
    ) -> Self {
        Self {
            encoder: encoder.into(),
            decoder: decoder.into(),
            joiner: joiner.into(),
            tokens: tokens.into(),
        }
    }

    fn validate(&self) -> Result<[String; 4], TranscribeError> {
        let paths = [&self.encoder, &self.decoder, &self.joiner, &self.tokens];
        let mut strings = Vec::with_capacity(paths.len());
        for path in paths {
            match path.metadata() {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    return Err(TranscribeError::Unavailable(VoiceUnavailable::ModelMissing));
                }
                Err(_) => {
                    return Err(TranscribeError::Unavailable(VoiceUnavailable::ModelInvalid));
                }
                Ok(metadata) if !metadata.is_file() => {
                    return Err(TranscribeError::Unavailable(VoiceUnavailable::ModelInvalid));
                }
                Ok(_) => {}
            }
            strings.push(
                path.to_str()
                    .ok_or(TranscribeError::Unavailable(VoiceUnavailable::ModelInvalid))?
                    .to_owned(),
            );
        }
        strings
            .try_into()
            .map_err(|_| TranscribeError::Unavailable(VoiceUnavailable::ModelInvalid))
    }
}

impl fmt::Debug for ParakeetModelFiles {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ParakeetModelFiles([REDACTED])")
    }
}

/// Offline Parakeet transcriber backed by the exact sherpa-onnx 2.0.0 binding.
pub struct ParakeetTranscriber {
    recognizer: Arc<OfflineRecognizer>,
}

impl fmt::Debug for ParakeetTranscriber {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ParakeetTranscriber([REDACTED])")
    }
}

impl ParakeetTranscriber {
    /// Validates user-provided model files and creates the native recognizer off-thread.
    ///
    /// No model is downloaded by this method. Missing or invalid files produce a typed
    /// availability error without including their filesystem paths in the error.
    ///
    /// # Errors
    ///
    /// Returns [`TranscribeError::LimitExceeded`] for a non-positive thread count,
    /// [`TranscribeError::Unavailable`] for missing or invalid model files or an unavailable
    /// engine, or [`TranscribeError::InferenceFailed`] if the blocking task cannot be joined.
    pub async fn load(
        files: ParakeetModelFiles,
        num_threads: i32,
    ) -> Result<Self, TranscribeError> {
        if num_threads <= 0 {
            return Err(TranscribeError::LimitExceeded);
        }
        tokio::task::spawn_blocking(move || {
            let [encoder, decoder, joiner, tokens] = files.validate()?;
            let mut config = OfflineRecognizerConfig::default();
            config.model_config.transducer = OfflineTransducerModelConfig {
                encoder: Some(encoder),
                decoder: Some(decoder),
                joiner: Some(joiner),
            };
            config.model_config.tokens = Some(tokens);
            config.model_config.provider = Some("cpu".to_owned());
            config.model_config.model_type = Some("nemo_transducer".to_owned());
            config.model_config.debug = false;
            config.model_config.num_threads = num_threads;
            let recognizer = OfflineRecognizer::create(&config)
                .ok_or(TranscribeError::Unavailable(VoiceUnavailable::ModelInvalid))?;
            Ok(Self {
                recognizer: Arc::new(recognizer),
            })
        })
        .await
        .map_err(|_| TranscribeError::Unavailable(VoiceUnavailable::EngineUnavailable))?
    }

    fn validate_request(request: &TranscriptionRequest) -> Result<(), TranscribeError> {
        if request.disclosure() != AudioDisclosure::LocalOnly {
            return Err(TranscribeError::ConsentRequired);
        }
        if request.format().sample_rate_hz() != MODEL_SAMPLE_RATE_HZ
            || request.format().channels() != 1
        {
            return Err(TranscribeError::UnsupportedFormat);
        }
        if request.cancellation().is_cancelled() {
            return Err(TranscribeError::Cancelled);
        }
        Ok(())
    }
}

impl Transcriber for ParakeetTranscriber {
    fn kind(&self) -> TranscriberKind {
        TranscriberKind::LocalParakeet
    }

    fn start(
        &self,
        request: TranscriptionRequest,
    ) -> VoiceFuture<'_, Result<Box<dyn TranscriptionSession>, TranscribeError>> {
        let recognizer = Arc::clone(&self.recognizer);
        Box::pin(async move {
            Self::validate_request(&request)?;
            let format = request.format();
            let limits = request.limits();
            Ok(Box::new(ParakeetSession {
                recognizer,
                format,
                limits,
                cancellation: request.cancellation().clone(),
                samples: Vec::new(),
                frames: 0,
                closed: false,
            }) as Box<dyn TranscriptionSession>)
        })
    }
}

struct ParakeetSession {
    recognizer: Arc<OfflineRecognizer>,
    format: PcmFormat,
    limits: VoiceLimits,
    cancellation: VoiceCancellation,
    samples: Vec<i16>,
    frames: u64,
    closed: bool,
}

impl TranscriptionSession for ParakeetSession {
    fn push(&mut self, chunk: PcmChunk) -> VoiceFuture<'_, Result<(), TranscribeError>> {
        Box::pin(async move {
            if self.closed {
                return Err(TranscribeError::ClosedSession);
            }
            if self.cancellation.is_cancelled() {
                self.samples.clear();
                self.closed = true;
                return Err(TranscribeError::Cancelled);
            }
            if chunk.format() != self.format {
                return Err(TranscribeError::UnsupportedFormat);
            }
            let chunk_frames = chunk.frames();
            if chunk_frames > self.limits.max_chunk_frames() {
                return Err(TranscribeError::LimitExceeded);
            }
            let total_frames = self
                .frames
                .checked_add(chunk_frames)
                .ok_or(TranscribeError::LimitExceeded)?;
            if total_frames > self.limits.max_audio_frames() {
                return Err(TranscribeError::LimitExceeded);
            }
            self.samples
                .try_reserve(chunk.samples().len())
                .map_err(|_| TranscribeError::LimitExceeded)?;
            self.samples.extend_from_slice(chunk.samples());
            self.frames = total_frames;
            Ok(())
        })
    }

    fn finish(&mut self) -> VoiceFuture<'_, Result<TranscriptText, TranscribeError>> {
        Box::pin(async move {
            if self.closed {
                return Err(TranscribeError::ClosedSession);
            }
            if self.cancellation.is_cancelled() {
                self.samples.clear();
                self.closed = true;
                return Err(TranscribeError::Cancelled);
            }
            if self.frames == 0 {
                self.closed = true;
                return Err(TranscribeError::InvalidAudio);
            }
            self.closed = true;
            let samples = std::mem::take(&mut self.samples);
            let recognizer = Arc::clone(&self.recognizer);
            let cancellation = self.cancellation.clone();
            let transcript_limit = self.limits.max_transcript_bytes();
            let transcript = tokio::task::spawn_blocking(move || {
                if cancellation.is_cancelled() {
                    return Err(TranscribeError::Cancelled);
                }
                let waveform = samples
                    .into_iter()
                    .map(|sample| f32::from(sample) / 32_768.0)
                    .collect::<Vec<_>>();
                let stream = recognizer.create_stream();
                stream.accept_waveform(MODEL_SAMPLE_RATE_HZ.cast_signed(), &waveform);
                recognizer.decode(&stream);
                if cancellation.is_cancelled() {
                    return Err(TranscribeError::Cancelled);
                }
                let result = stream
                    .get_result()
                    .ok_or(TranscribeError::InferenceFailed)?;
                let text = result.text.trim();
                if text.is_empty() {
                    return Err(TranscribeError::InferenceFailed);
                }
                TranscriptText::new(text, transcript_limit)
                    .map_err(|_| TranscribeError::LimitExceeded)
            })
            .await
            .map_err(|_| TranscribeError::InferenceFailed)??;
            if self.cancellation.is_cancelled() {
                return Err(TranscribeError::Cancelled);
            }
            Ok(transcript)
        })
    }

    fn cancel(&mut self) -> VoiceFuture<'_, ()> {
        Box::pin(async move {
            self.cancellation.cancel();
            self.samples.clear();
            self.closed = true;
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use hull_core::{
        AudioDisclosure, PcmFormat, TranscribeError, TranscriptionRequest, VoiceCancellation,
        VoiceLimits, VoiceSessionId, VoiceUnavailable,
    };

    use super::{ParakeetModelFiles, ParakeetTranscriber};

    #[test]
    fn model_paths_debug_is_redacted() {
        let files = ParakeetModelFiles::new(
            "/private/model/encoder.onnx",
            "/private/model/decoder.onnx",
            "/private/model/joiner.onnx",
            "/private/model/tokens.txt",
        );
        let debug = format!("{files:?}");
        assert!(debug.contains("[REDACTED]"));
        assert!(!debug.contains("/private/model"));
    }

    #[tokio::test]
    async fn missing_models_fail_without_download_or_path_disclosure() {
        let root = PathBuf::from("target/hull-voice-test-missing-model-assets");
        let files = ParakeetModelFiles::new(
            root.join("encoder.onnx"),
            root.join("decoder.onnx"),
            root.join("joiner.onnx"),
            root.join("tokens.txt"),
        );
        let error = ParakeetTranscriber::load(files, 1).await.unwrap_err();
        assert_eq!(
            error,
            TranscribeError::Unavailable(VoiceUnavailable::ModelMissing)
        );
        assert_eq!(format!("{error:?}"), "Unavailable(ModelMissing)");
    }

    #[test]
    fn request_types_expose_only_the_explicit_local_or_consent_route() {
        let request = TranscriptionRequest::new(
            VoiceSessionId::new(),
            PcmFormat::new(16_000, 1).unwrap(),
            VoiceLimits::new(16_000, 3_200, 512).unwrap(),
            AudioDisclosure::LocalOnly,
            VoiceCancellation::new(),
        );
        assert_eq!(request.disclosure(), AudioDisclosure::LocalOnly);
        assert_eq!(request.format().sample_rate_hz(), 16_000);
        assert_eq!(ParakeetTranscriber::validate_request(&request), Ok(()));
    }
}
