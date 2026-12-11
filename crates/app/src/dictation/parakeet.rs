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
use hull_voice::{ParakeetTranscriber, VoiceError, transcribe};
use tokio::{
    runtime::Handle,
    sync::{Mutex as AsyncMutex, OnceCell},
};

/// Transcribing a full minute can take a while, and the default wait would cut it off.
const TRANSCRIPTION_WAIT: Duration = Duration::from_secs(120);
const SAMPLE_RATE: u32 = 16_000;

/// One loaded model per installed model directory, shared by every composer. Recordings stay in
/// each session; only recognition goes through here, one decode at a time.
#[derive(Default)]
struct SharedModel {
    transcriber: OnceCell<ParakeetTranscriber>,
    decoding: AsyncMutex<()>,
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

    /// Loads the model on first use; a failed load is retried by the next recording.
    async fn transcribe(&self, root: &Path, samples: Vec<i16>) -> Result<String, VoiceError> {
        let transcriber = self
            .transcriber
            .get_or_try_init(|| ParakeetTranscriber::load(root))
            .await?;
        let _decoding = self.decoding.lock().await;
        let text = transcribe(transcriber, samples, SAMPLE_RATE).await?;
        Ok(text.as_str().to_owned())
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
            sink,
            root: self.root.clone(),
            executor: self.executor.clone(),
            model: Arc::clone(&self.model),
        }))
    }
}

struct Session {
    samples: Vec<i16>,
    sink: SpeechSink,
    root: PathBuf,
    executor: Handle,
    model: Arc<SharedModel>,
}

impl RecognitionSession for Session {
    fn push_audio(&mut self, samples: &[i16], _: &mut App) {
        self.samples.extend_from_slice(samples);
    }

    /// Loads the model on first use, then transcribes everything recorded in one pass.
    fn finish(&mut self, cx: &mut App) {
        let samples = std::mem::take(&mut self.samples);
        let (root, model) = (self.root.clone(), Arc::clone(&self.model));
        let job = self
            .executor
            .spawn(async move { model.transcribe(&root, samples).await });
        let sink = self.sink.clone();
        cx.spawn(async move |cx| {
            let outcome = job.await;
            cx.update(|cx| match outcome {
                Ok(Ok(text)) => {
                    sink.phrase(text, cx);
                    sink.finish(cx);
                }
                Ok(Err(error)) => sink.error(SpeechError::recognizer(error), cx),
                Err(error) => sink.error(SpeechError::recognizer(error), cx),
            });
        })
        .detach();
    }
}
