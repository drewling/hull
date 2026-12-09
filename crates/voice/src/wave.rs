use std::{
    fs::File,
    io::{BufReader, Read as _},
    path::{Path, PathBuf},
};

use hound::{SampleFormat, WavReader};
use hull_core::TranscriptText;
use thiserror::Error;
use tokio_util::sync::CancellationToken;

use crate::{ParakeetTranscriber, VoiceError, transcribe};

const MAX_SECONDS: u32 = 60;
const MAX_FILE_BYTES: u64 = 48 * 1024 * 1024;
static IMPORT_SLOT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

#[derive(Debug, Error)]
pub enum WaveImportError {
    #[error("Could not read this WAV file.")]
    Unreadable,
    #[error("Choose a mono or stereo PCM or float WAV file.")]
    Unsupported,
    #[error("Choose a WAV file up to 60 seconds and 48 MiB.")]
    TooLong,
    #[error("Another audio file is still being processed. Try again in a moment.")]
    Busy,
    #[error("Audio import was canceled.")]
    Canceled,
    #[error(transparent)]
    Voice(#[from] VoiceError),
}

/// Transcribes a selected WAV using the installed local model.
///
/// # Errors
/// Rejects unreadable, unsupported or oversized files, canceled work and failed local models.
pub async fn transcribe_wave(
    artifact_root: PathBuf,
    path: PathBuf,
    cancellation: CancellationToken,
) -> Result<TranscriptText, WaveImportError> {
    check_canceled(&cancellation)?;
    let _permit = IMPORT_SLOT
        .try_acquire()
        .map_err(|_| WaveImportError::Busy)?;
    let reading = cancellation.clone();
    let (samples, rate) = tokio::task::spawn_blocking(move || read_wave(&path, &reading))
        .await
        .map_err(|_| WaveImportError::Unreadable)??;
    check_canceled(&cancellation)?;
    let recognizer = ParakeetTranscriber::load(&artifact_root).await?;
    check_canceled(&cancellation)?;
    // Once inference starts, keep the import slot until the native recognizer returns.
    let text = transcribe(&recognizer, samples, rate).await?;
    check_canceled(&cancellation)?;
    Ok(text)
}

fn check_canceled(cancellation: &CancellationToken) -> Result<(), WaveImportError> {
    if cancellation.is_cancelled() {
        return Err(WaveImportError::Canceled);
    }
    Ok(())
}

fn read_wave(
    path: &Path,
    cancellation: &CancellationToken,
) -> Result<(Vec<i16>, u32), WaveImportError> {
    check_canceled(cancellation)?;
    let file = File::open(path).map_err(|_| WaveImportError::Unreadable)?;
    let metadata = file.metadata().map_err(|_| WaveImportError::Unreadable)?;
    if !metadata.is_file() {
        return Err(WaveImportError::Unreadable);
    }
    if metadata.len() > MAX_FILE_BYTES {
        return Err(WaveImportError::TooLong);
    }
    let wave = WavReader::new(BufReader::new(file.take(MAX_FILE_BYTES)))
        .map_err(|_| WaveImportError::Unsupported)?;
    let spec = wave.spec();
    if !(1..=2).contains(&spec.channels) || !(8_000..=96_000).contains(&spec.sample_rate) {
        return Err(WaveImportError::Unsupported);
    }
    let frames = wave.duration();
    if frames == 0 {
        return Err(WaveImportError::Unreadable);
    }
    if frames > MAX_SECONDS * spec.sample_rate {
        return Err(WaveImportError::TooLong);
    }
    let samples = match (spec.sample_format, spec.bits_per_sample) {
        (SampleFormat::Int, bits @ (8 | 16 | 24 | 32)) => {
            let scale = 2_f64.powi(i32::from(bits) - 1);
            mono_samples(
                wave.into_samples::<i32>()
                    .map(|sample| sample.map(|sample| f64::from(sample) / scale)),
                spec.channels,
                frames,
                cancellation,
            )?
        }
        (SampleFormat::Float, 32) => mono_samples(
            wave.into_samples::<f32>()
                .map(|sample| sample.map(f64::from)),
            spec.channels,
            frames,
            cancellation,
        )?,
        _ => return Err(WaveImportError::Unsupported),
    };
    Ok((samples, spec.sample_rate))
}

fn mono_samples(
    mut samples: impl Iterator<Item = hound::Result<f64>>,
    channels: u16,
    frames: u32,
    cancellation: &CancellationToken,
) -> Result<Vec<i16>, WaveImportError> {
    let mut mono = Vec::with_capacity(frames as usize);
    for frame in 0..frames {
        if frame % 4096 == 0 {
            check_canceled(cancellation)?;
        }
        let mut sum = 0.0;
        for _ in 0..channels {
            let sample = samples
                .next()
                .and_then(Result::ok)
                .filter(|sample| sample.is_finite())
                .ok_or(WaveImportError::Unreadable)?;
            sum += sample.clamp(-1.0, 1.0);
        }
        let normalized = sum / f64::from(channels);
        mono.push((normalized * 32_768.0).round() as i16);
    }
    Ok(mono)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hound::{WavSpec, WavWriter};

    #[test]
    fn downmix_preserves_frame_count_and_source_rate() {
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("stereo.wav");
        let spec = WavSpec {
            channels: 2,
            sample_rate: 44_100,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        let mut writer = WavWriter::create(&path, spec).unwrap();
        for sample in [32_000_i16, -32_000, 4_000, 8_000] {
            writer.write_sample(sample).unwrap();
        }
        writer.finalize().unwrap();
        assert_eq!(
            read_wave(&path, &CancellationToken::new()).unwrap(),
            (vec![0, 6_000], 44_100)
        );
    }

    #[test]
    fn duration_and_file_size_are_bounded_before_model_use() {
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("oversized.wav");
        File::create(&path)
            .unwrap()
            .set_len(MAX_FILE_BYTES + 1)
            .unwrap();
        let cancellation = CancellationToken::new();
        assert!(matches!(
            read_wave(&path, &cancellation),
            Err(WaveImportError::TooLong)
        ));

        let path = scratch.path().join("too-long.wav");
        let spec = WavSpec {
            channels: 1,
            sample_rate: 8_000,
            bits_per_sample: 8,
            sample_format: SampleFormat::Int,
        };
        let mut writer = WavWriter::create(&path, spec).unwrap();
        for _ in 0..=spec.sample_rate * MAX_SECONDS {
            writer.write_sample(0_i8).unwrap();
        }
        writer.finalize().unwrap();
        assert!(matches!(
            read_wave(&path, &cancellation),
            Err(WaveImportError::TooLong)
        ));
    }

    #[test]
    fn non_finite_or_truncated_samples_are_rejected() {
        let unreadable = |value| matches!(value, Err(WaveImportError::Unreadable));
        let cancellation = CancellationToken::new();
        assert!(unreadable(mono_samples(
            [Ok(f64::NAN)].into_iter(),
            1,
            1,
            &cancellation
        )));
        assert!(unreadable(mono_samples(
            [Ok(0.0)].into_iter(),
            2,
            1,
            &cancellation
        )));
    }

    #[test]
    fn cancellation_stops_reading_before_the_end_of_the_wave() {
        let cancellation = CancellationToken::new();
        let mut read_count = 0;
        let samples = (0..16_000).map(|index| {
            read_count += 1;
            if index == 100 {
                cancellation.cancel();
            }
            Ok(0.0)
        });
        assert!(matches!(
            mono_samples(samples, 1, 16_000, &cancellation),
            Err(WaveImportError::Canceled)
        ));
        assert!(read_count < 16_000);
    }

    #[tokio::test]
    async fn already_canceled_import_does_not_attempt_to_open_the_wave() {
        let scratch = tempfile::tempdir().unwrap();
        let cancellation = CancellationToken::new();
        cancellation.cancel();
        assert!(matches!(
            transcribe_wave(
                scratch.path().into(),
                scratch.path().join("missing.wav"),
                cancellation
            )
            .await,
            Err(WaveImportError::Canceled)
        ));
    }
}
