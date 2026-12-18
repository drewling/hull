//! The local Parakeet recognizer behind `SpeechState`.
//!
//! ponytail: gpui-component's `speech` module replaces our capture code (microphone, resampling,
//! permission check, session fence), but it has no capture-only build: the feature also links
//! the system recognizer, which `system_fallback(false)` keeps unused so no audio leaves the Mac.
//! Drop that fallback if upstream splits capture from recognition.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};

use gpui::{App, Context};
use gpui_component::speech::{
    RecognitionSession, SpeechError, SpeechRecognizer, SpeechSink, SpeechState,
};
use hull_voice::{ParakeetTranscriber, VoiceError, take_piece, transcribe};
use tokio::{runtime::Handle, sync::Mutex as AsyncMutex, task::JoinHandle, time::Instant};

/// Earlier minutes are decoded while recording, so stopping waits for at most the last minute or
/// so; that can still outlast the default wait.
const TRANSCRIPTION_WAIT: Duration = Duration::from_secs(120);
/// The loaded model holds about 650 MB, so it goes once dictation stops for this long.
const IDLE_UNLOAD: Duration = Duration::from_secs(180);

/// One loaded model per installed model directory, shared by every composer. Recordings stay in
/// each session; only recognition goes through here, one decode at a time.
#[derive(Default)]
struct SharedModel {
    loaded: AsyncMutex<Option<Loaded>>,
}

struct Loaded {
    transcriber: ParakeetTranscriber,
    last_used: Instant,
}

impl SharedModel {
    fn for_root(root: &Path) -> Arc<Self> {
        static MODELS: LazyLock<Mutex<HashMap<PathBuf, Arc<SharedModel>>>> =
            LazyLock::new(Mutex::default);
        let mut models = MODELS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Arc::clone(models.entry(root.to_owned()).or_default())
    }

    /// Loads the model unless it is still in memory; a failed load is retried by the next
    /// recording. Holding the lock throughout keeps a decode from losing its model.
    async fn transcribe(
        self: Arc<Self>,
        root: &Path,
        samples: Vec<i16>,
    ) -> Result<String, VoiceError> {
        let mut guard = self.loaded.lock().await;
        let loaded = match guard.take() {
            Some(loaded) => guard.insert(loaded),
            None => guard.insert(Loaded {
                transcriber: ParakeetTranscriber::load(root).await?,
                last_used: Instant::now(),
            }),
        };
        // The model stays in place while it decodes, so a cancelled piece cannot drop it.
        let text = transcribe(&loaded.transcriber, samples).await;
        let last_used = Instant::now();
        loaded.last_used = last_used;
        drop(guard);
        tokio::spawn(self.unload_when_idle(last_used + IDLE_UNLOAD));
        text
    }

    /// Drops the model at `deadline` unless a later recording used it.
    async fn unload_when_idle(self: Arc<Self>, deadline: Instant) {
        tokio::time::sleep_until(deadline).await;
        let mut loaded = self.loaded.lock().await;
        if loaded
            .as_ref()
            .is_some_and(|loaded| loaded.last_used + IDLE_UNLOAD <= deadline)
        {
            *loaded = None;
        }
    }
}

pub(super) fn speech_state(
    root: Option<PathBuf>,
    executor: Handle,
    cx: &mut Context<SpeechState>,
) -> SpeechState {
    let state = SpeechState::new(cx)
        .system_fallback(false)
        .stop_timeout(TRANSCRIPTION_WAIT);
    match root {
        Some(root) => state.recognizer(Parakeet {
            model: SharedModel::for_root(&root),
            root,
            executor,
        }),
        None => state,
    }
}

pub(super) fn model_installed(root: &Path) -> bool {
    hull_voice::model_installed(root)
}

struct Parakeet {
    root: PathBuf,
    executor: Handle,
    model: Arc<SharedModel>,
}

impl SpeechRecognizer for Parakeet {
    fn start(
        &self,
        sink: SpeechSink,
        cx: &mut App,
    ) -> Result<Box<dyn RecognitionSession>, SpeechError> {
        sink.ready(cx);
        Ok(Box::new(Session {
            samples: Vec::new(),
            pieces: Vec::new(),
            sink,
            root: self.root.clone(),
            executor: self.executor.clone(),
            model: Arc::clone(&self.model),
        }))
    }
}

struct Session {
    /// Audio not yet sent for recognition.
    samples: Vec<i16>,
    /// Earlier pieces of the recording, in order, each being or already transcribed.
    pieces: Vec<JoinHandle<Result<String, VoiceError>>>,
    sink: SpeechSink,
    root: PathBuf,
    executor: Handle,
    model: Arc<SharedModel>,
}

impl Session {
    /// Loads the model on first use, then transcribes `samples` after the pieces before it.
    fn transcribe(&self, samples: Vec<i16>) -> JoinHandle<Result<String, VoiceError>> {
        let (root, model) = (self.root.clone(), Arc::clone(&self.model));
        self.executor
            .spawn(async move { model.transcribe(&root, samples).await })
    }
}

impl RecognitionSession for Session {
    fn push_audio(&mut self, samples: &[i16], _: &mut App) {
        self.samples.extend_from_slice(samples);
        while let Some(piece) = take_piece(&mut self.samples) {
            let job = self.transcribe(piece);
            self.pieces.push(job);
        }
    }

    fn finish(&mut self, cx: &mut App) {
        let rest = std::mem::take(&mut self.samples);
        let last = self.transcribe(rest);
        let mut pieces = std::mem::take(&mut self.pieces);
        pieces.push(last);
        let sink = self.sink.clone();
        cx.spawn(async move |cx| {
            let mut text = Vec::with_capacity(pieces.len());
            let mut failure = None;
            for piece in pieces {
                match piece.await {
                    Ok(Ok(piece)) if piece.is_empty() => {}
                    Ok(Ok(piece)) => text.push(piece),
                    Ok(Err(error)) => failure = Some(SpeechError::recognizer(error)),
                    Err(error) => failure = Some(SpeechError::recognizer(error)),
                }
                if failure.is_some() {
                    break;
                }
            }
            if text.is_empty() && failure.is_none() {
                failure = Some(SpeechError::recognizer(VoiceError::TranscriptionFailed));
            }
            cx.update(|cx| match failure {
                Some(error) => sink.error(error, cx),
                None => {
                    sink.phrase(text.join(" "), cx);
                    sink.finish(cx);
                }
            });
        })
        .detach();
    }
}

impl Drop for Session {
    /// A cancelled recording stops decoding its earlier pieces.
    fn drop(&mut self) {
        for piece in &self.pieces {
            piece.abort();
        }
    }
}
