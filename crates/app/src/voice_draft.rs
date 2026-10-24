//! Bounded sample-audio path used to preview how voice drafts enter the composer.
//!
//! The bundled preview transcriber is deliberately deterministic. It is not presented as a
//! speech-recognition model and never accesses a microphone or external service.
use hull_core::{
    AudioDisclosure, PcmChunk, PcmFormat, TranscribeError, Transcriber, TranscriberKind,
    TranscriptText, TranscriptionRequest, TranscriptionSession, VoiceCancellation, VoiceFuture,
    VoiceLimits, VoiceSessionId,
};

const SAMPLE_RATE_HZ: u32 = 16_000;
const SAMPLE_TRANSCRIPT: &str = "Sample voice draft. Replace this text before sending.";
const SAMPLE_FRAMES: usize = 1_600;
const SAMPLE_DATA_BYTES: usize = SAMPLE_FRAMES * 2;
const SAMPLE_DATA_BYTES_U32: u32 = 3_200;

/// Runs a small, deterministic sample through the same bounded Transcriber interface as real
/// local speech recognition. The sample result is explicitly a preview, not inferred speech.
pub(crate) async fn sample_voice_draft() -> Result<String, TranscribeError> {
    let (format, samples) = decode_sample_wav(&sample_wav())?;
    let limits = VoiceLimits::new(SAMPLE_RATE_HZ.into(), 1_600, 256)?;
    let cancellation = VoiceCancellation::new();
    let request = TranscriptionRequest::new(
        VoiceSessionId::new(),
        format,
        limits,
        AudioDisclosure::LocalOnly,
        cancellation,
    );
    let transcriber = SampleTranscriber;
    let mut session = transcriber.start(request).await?;
    session.push(PcmChunk::new(format, samples)?).await?;
    Ok(session.finish().await?.as_str().to_owned())
}

fn sample_wav() -> Vec<u8> {
    let mut wav = Vec::with_capacity(44 + SAMPLE_DATA_BYTES);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36_u32 + SAMPLE_DATA_BYTES_U32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&SAMPLE_RATE_HZ.to_le_bytes());
    wav.extend_from_slice(&(SAMPLE_RATE_HZ * 2).to_le_bytes());
    wav.extend_from_slice(&2_u16.to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&SAMPLE_DATA_BYTES_U32.to_le_bytes());
    wav.resize(44 + SAMPLE_DATA_BYTES, 0);
    wav
}

fn decode_sample_wav(wav: &[u8]) -> Result<(PcmFormat, Vec<i16>), TranscribeError> {
    if wav.len() < 44
        || &wav[..4] != b"RIFF"
        || &wav[8..12] != b"WAVE"
        || &wav[12..16] != b"fmt "
        || &wav[36..40] != b"data"
    {
        return Err(TranscribeError::InvalidAudio);
    }
    let encoding = u16::from_le_bytes([wav[20], wav[21]]);
    let channels = u16::from_le_bytes([wav[22], wav[23]]);
    let sample_rate = u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]);
    let bits_per_sample = u16::from_le_bytes([wav[34], wav[35]]);
    let data_len = usize::try_from(u32::from_le_bytes([wav[40], wav[41], wav[42], wav[43]]))
        .map_err(|_| TranscribeError::LimitExceeded)?;
    let data_end = 44_usize
        .checked_add(data_len)
        .ok_or(TranscribeError::LimitExceeded)?;
    let data = wav.get(44..data_end).ok_or(TranscribeError::InvalidAudio)?;
    if encoding != 1 || bits_per_sample != 16 || sample_rate != SAMPLE_RATE_HZ || channels != 1 {
        return Err(TranscribeError::UnsupportedFormat);
    }
    if data.is_empty() || !data.len().is_multiple_of(2) || data.len() > SAMPLE_FRAMES * 2 {
        return Err(TranscribeError::LimitExceeded);
    }
    let samples = data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|[low, high]| i16::from_le_bytes([*low, *high]))
        .collect();
    Ok((PcmFormat::new(sample_rate, channels)?, samples))
}

struct SampleTranscriber;

impl Transcriber for SampleTranscriber {
    fn kind(&self) -> TranscriberKind {
        TranscriberKind::SamplePreview
    }

    fn start(
        &self,
        request: TranscriptionRequest,
    ) -> VoiceFuture<'_, Result<Box<dyn TranscriptionSession>, TranscribeError>> {
        Box::pin(async move {
            if request.disclosure() != AudioDisclosure::LocalOnly
                || request.format() != PcmFormat::new(SAMPLE_RATE_HZ, 1)?
            {
                return Err(TranscribeError::UnsupportedFormat);
            }
            Ok(Box::new(SampleSession {
                format: request.format(),
                limits: request.limits(),
                cancellation: request.cancellation().clone(),
                frames: 0,
                closed: false,
            }) as Box<dyn TranscriptionSession>)
        })
    }
}

struct SampleSession {
    format: PcmFormat,
    limits: VoiceLimits,
    cancellation: VoiceCancellation,
    frames: u64,
    closed: bool,
}

impl TranscriptionSession for SampleSession {
    fn push(&mut self, chunk: PcmChunk) -> VoiceFuture<'_, Result<(), TranscribeError>> {
        Box::pin(async move {
            if self.closed {
                return Err(TranscribeError::ClosedSession);
            }
            if self.cancellation.is_cancelled() {
                return Err(TranscribeError::Cancelled);
            }
            if chunk.format() != self.format || chunk.frames() > self.limits.max_chunk_frames() {
                return Err(TranscribeError::UnsupportedFormat);
            }
            self.frames = self
                .frames
                .checked_add(chunk.frames())
                .filter(|frames| *frames <= self.limits.max_audio_frames())
                .ok_or(TranscribeError::LimitExceeded)?;
            Ok(())
        })
    }

    fn finish(&mut self) -> VoiceFuture<'_, Result<TranscriptText, TranscribeError>> {
        Box::pin(async move {
            if self.closed {
                return Err(TranscribeError::ClosedSession);
            }
            self.closed = true;
            if self.cancellation.is_cancelled() {
                return Err(TranscribeError::Cancelled);
            }
            if self.frames == 0 {
                return Err(TranscribeError::InvalidAudio);
            }
            TranscriptText::new(SAMPLE_TRANSCRIPT, self.limits.max_transcript_bytes())
                .map_err(|_| TranscribeError::LimitExceeded)
        })
    }

    fn cancel(&mut self) -> VoiceFuture<'_, ()> {
        Box::pin(async move {
            self.cancellation.cancel();
            self.closed = true;
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{decode_sample_wav, sample_voice_draft, sample_wav};

    #[tokio::test]
    async fn sample_voice_preview_returns_an_editable_composer_draft_text() {
        let draft = sample_voice_draft().await.unwrap();
        assert_eq!(
            draft,
            "Sample voice draft. Replace this text before sending."
        );
    }

    #[test]
    fn sample_audio_rejects_truncated_wav_data() {
        assert_eq!(
            decode_sample_wav(&sample_wav()[..20]).unwrap_err(),
            hull_core::TranscribeError::InvalidAudio
        );
    }
}
