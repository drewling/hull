//! Local Parakeet dictation: the pinned model install and `transcribe`. The app owns the
//! microphone, so audio never reaches this crate except as samples the caller already holds.

pub mod install;
#[cfg(feature = "transcribe")]
mod transcribe;

use std::io;
use thiserror::Error;

pub use install::{
    InstallPhase, MODEL_DOWNLOAD_BYTES, ModelState, install_voice_model, model_directory,
    model_installed, model_state,
};
#[cfg(feature = "transcribe")]
pub use transcribe::{ParakeetTranscriber, transcribe};

/// Samples per second the recognizer takes.
pub const SAMPLE_RATE: u32 = 16_000;
const SAMPLES_PER_SECOND: usize = SAMPLE_RATE as usize;
/// Recognition slows sharply past a minute of audio (8 s for one minute, 72 s for six), so a
/// recording is decoded a minute at a time while it is still being made.
const PIECE: usize = 60 * SAMPLES_PER_SECOND;
/// The cut falls at the quietest 20 ms in a piece's last 10 s, so it rarely splits a word.
const CUT_SEARCH: usize = 10 * SAMPLES_PER_SECOND;
const CUT_FRAME: usize = SAMPLES_PER_SECOND / 50;
/// The live draft decodes the recording's latest words again about once a second, so its pieces
/// stay short enough to keep that cheap. They never reach the final transcript.
const DRAFT_PIECE: usize = 6 * SAMPLES_PER_SECOND;
const DRAFT_CUT_SEARCH: usize = 2 * SAMPLES_PER_SECOND;

/// Splits off the recording's first piece once a full one has arrived.
#[must_use]
pub fn take_piece(samples: &mut Vec<i16>) -> Option<Vec<i16>> {
    split_at_quietest(samples, PIECE, CUT_SEARCH)
}

/// Like [`take_piece`], for the shorter pieces of the live draft.
#[must_use]
pub fn take_draft_piece(samples: &mut Vec<i16>) -> Option<Vec<i16>> {
    split_at_quietest(samples, DRAFT_PIECE, DRAFT_CUT_SEARCH)
}

fn split_at_quietest(samples: &mut Vec<i16>, length: usize, search: usize) -> Option<Vec<i16>> {
    if samples.len() < length {
        return None;
    }
    let cut = (length - search..length)
        .step_by(CUT_FRAME)
        .min_by_key(|&at| {
            samples[at..at + CUT_FRAME]
                .iter()
                .map(|sample| u64::from(sample.unsigned_abs()))
                .sum::<u64>()
        })
        .map_or(length, |at| at + CUT_FRAME / 2);
    let rest = samples.split_off(cut);
    Some(std::mem::replace(samples, rest))
}

#[derive(Debug, Error)]
pub enum VoiceError {
    #[error("the local voice model is not installed")]
    ModelMissing,
    #[error("the local voice model is invalid or unavailable")]
    ModelInvalid,
    #[error("local transcription failed")]
    TranscriptionFailed,
    #[error("voice model download failed: {0}")]
    Download(#[from] reqwest::Error),
    #[error("voice model installation I/O failed: {0}")]
    Io(#[from] io::Error),
    #[error("the downloaded voice model archive did not match its published size or SHA-256")]
    ChecksumMismatch,
    #[error("the voice model archive is incomplete or has an unsupported layout")]
    InvalidArchive,
    #[error(
        "Hull could not confirm it can safely replace the voice model folder; move it away before reinstalling"
    )]
    IncompleteInstallation,
    #[error(
        "the voice model folder was moved to {0} and could not be put back; nothing was deleted"
    )]
    FolderKept(std::path::PathBuf),
    #[error("voice model installation was canceled")]
    Cancelled,
    #[error("voice model installer worker failed: {0}")]
    Worker(#[from] tokio::task::JoinError),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_recordings_split_at_the_quietest_point_near_each_minute() {
        let mut samples = vec![1_000_i16; PIECE * 2 + 5];
        let quiet = PIECE - 3 * SAMPLES_PER_SECOND;
        samples[quiet..quiet + CUT_FRAME].fill(0);
        let first = take_piece(&mut samples).unwrap();
        assert_eq!(first.len(), quiet + CUT_FRAME / 2);
        let second = take_piece(&mut samples).unwrap();
        assert!((PIECE - CUT_SEARCH..=PIECE).contains(&second.len()));
        assert_eq!(take_piece(&mut samples), None);
        assert_eq!(first.len() + second.len() + samples.len(), PIECE * 2 + 5);
    }
}
