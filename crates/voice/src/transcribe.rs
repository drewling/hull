use std::{path::Path, sync::Arc};

use hull_core::TranscriptText;
use sherpa_onnx::{OfflineRecognizer, OfflineRecognizerConfig, OfflineTransducerModelConfig};

use crate::{VoiceError, install::MODEL_FILES, model_directory};

const TRANSCRIPT_LIMIT_BYTES: u64 = 16 * 1024;
const THREADS: i32 = 2;

/// Offline Parakeet recognizer, loaded once and shared.
#[derive(Clone)]
pub struct ParakeetTranscriber {
    recognizer: Arc<OfflineRecognizer>,
}

impl ParakeetTranscriber {
    /// Loads the installed model on a blocking thread. Never downloads anything.
    ///
    /// # Errors
    /// `ModelMissing` when the install is incomplete, `ModelInvalid` when the engine rejects it.
    pub async fn load(artifact_root: &Path) -> Result<Self, VoiceError> {
        if !crate::model_installed(artifact_root) {
            return Err(VoiceError::ModelMissing);
        }
        let directory = model_directory(artifact_root);
        tokio::task::spawn_blocking(move || {
            let [encoder, decoder, joiner, tokens] = MODEL_FILES.map(|name| {
                directory
                    .join(name)
                    .to_str()
                    .map(str::to_owned)
                    .ok_or(VoiceError::ModelInvalid)
            });
            let mut config = OfflineRecognizerConfig::default();
            config.model_config.transducer = OfflineTransducerModelConfig {
                encoder: Some(encoder?),
                decoder: Some(decoder?),
                joiner: Some(joiner?),
            };
            config.model_config.tokens = Some(tokens?);
            config.model_config.provider = Some("cpu".to_owned());
            config.model_config.model_type = Some("nemo_transducer".to_owned());
            config.model_config.num_threads = THREADS;
            let recognizer = OfflineRecognizer::create(&config).ok_or(VoiceError::ModelInvalid)?;
            Ok(Self {
                recognizer: Arc::new(recognizer),
            })
        })
        .await?
    }
}

/// Transcribes mono 16-bit samples on a blocking thread.
///
/// # Errors
/// `TranscriptionFailed` when the engine returns no text or the worker cannot be joined.
pub async fn transcribe(
    transcriber: &ParakeetTranscriber,
    samples: Vec<i16>,
    sample_rate: u32,
) -> Result<TranscriptText, VoiceError> {
    let recognizer = Arc::clone(&transcriber.recognizer);
    tokio::task::spawn_blocking(move || {
        let waveform = samples
            .into_iter()
            .map(|sample| f32::from(sample) / 32_768.0)
            .collect::<Vec<_>>();
        let stream = recognizer.create_stream();
        stream.accept_waveform(sample_rate.cast_signed(), &waveform);
        recognizer.decode(&stream);
        let result = stream.get_result().ok_or(VoiceError::TranscriptionFailed)?;
        TranscriptText::new(result.text.trim(), TRANSCRIPT_LIMIT_BYTES)
            .map_err(|_| VoiceError::TranscriptionFailed)
    })
    .await
    .map_err(|_| VoiceError::TranscriptionFailed)?
}
