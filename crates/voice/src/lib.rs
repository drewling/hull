//! Local Parakeet dictation: the pinned model install and `transcribe`. The app owns the
//! microphone, so audio never reaches this crate except as samples the caller already holds.

pub mod install;
#[cfg(feature = "transcribe")]
mod transcribe;
#[cfg(feature = "transcribe")]
mod wave;

use std::io;
use thiserror::Error;

pub use install::{
    InstallPhase, MODEL_DOWNLOAD_BYTES, ModelState, install_voice_model, model_directory,
    model_installed, model_state,
};
#[cfg(feature = "transcribe")]
pub use transcribe::{ParakeetTranscriber, transcribe};
#[cfg(feature = "transcribe")]
pub use wave::{WaveImportError, transcribe_wave};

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
