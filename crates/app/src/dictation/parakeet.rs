//! The local Parakeet recognizer behind `SpeechState`.
//!
//! ponytail: gpui-component's `speech` module replaces our capture code (microphone, resampling,
//! permission check, session fence), but it has no capture-only build: the feature also links
//! the system recognizer, which `system_fallback(false)` keeps unused so no audio leaves the Mac.
//! Drop that fallback if upstream splits capture from recognition.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};

use gpui::{App, Context};
use gpui_component::speech::{
    RecognitionSession, SpeechError, SpeechRecognizer, SpeechSink, SpeechState,
};
use hull_voice::{
    ParakeetTranscriber, SAMPLE_RATE, VoiceError, take_draft_piece, take_piece, transcribe,
};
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

    /// Loads the model while the recording that will need it is still being spoken. Returns when
    /// it was loaded, if this call did it.
    async fn preload(self: Arc<Self>, root: PathBuf) -> Option<Instant> {
        let mut guard = self.loaded.lock().await;
        let now = Instant::now();
        if let Some(loaded) = guard.as_mut() {
            // Keeps an older idle timer from dropping it mid-recording.
            loaded.last_used = now;
            drop(guard);
            tokio::spawn(self.unload_when_idle(now + IDLE_UNLOAD));
            return None;
        }
        match ParakeetTranscriber::load(&root).await {
            Ok(transcriber) => {
                let last_used = Instant::now();
                *guard = Some(Loaded {
                    transcriber,
                    last_used,
                });
                Some(last_used)
            }
            // The decode tries again and reports it.
            Err(error) => {
                tracing::warn!(%error, "could not load the speech model ahead of transcription");
                None
            }
        }
    }

    /// Frees a model loaded for a recording that was cancelled, unless another has used it.
    async fn unload_unused(self: Arc<Self>, preload: JoinHandle<Option<Instant>>) {
        if let Ok(Some(loaded_at)) = preload.await {
            let mut loaded = self.loaded.lock().await;
            if loaded
                .as_ref()
                .is_some_and(|loaded| loaded.last_used == loaded_at)
            {
                *loaded = None;
            }
        }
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
        _: &mut App,
    ) -> Result<Box<dyn RecognitionSession>, SpeechError> {
        let preload = self
            .executor
            .spawn(Arc::clone(&self.model).preload(self.root.clone()));
        Ok(Box::new(Session {
            preload: Some(preload),
            opening: Some(Instant::now()),
            draft: Draft::default(),
            samples: Vec::new(),
            pieces: Vec::new(),
            sink,
            root: self.root.clone(),
            executor: self.executor.clone(),
            model: Arc::clone(&self.model),
        }))
    }
}

/// The words so far, shown while recording. It decodes its own copy of the audio, so the final
/// transcript is the same with or without it.
#[derive(Default)]
struct Draft {
    /// Audio after the settled words.
    heard: Vec<i16>,
    /// Words of earlier pieces, which are not decoded again.
    settled: Rc<RefCell<String>>,
    /// Audio that arrived since the last decode started.
    unread: usize,
    /// One decode at a time: a slow Mac shows the words later instead of queueing work.
    decoding: Rc<Cell<bool>>,
}

struct Session {
    draft: Draft,
    /// The model load started with this recording, until the recording is finished.
    preload: Option<JoinHandle<Option<Instant>>>,
    /// When the microphone was asked for, until its first audio arrives.
    opening: Option<Instant>,
    /// Audio not yet sent for recognition.
    samples: Vec<i16>,
    /// Earlier pieces of the recording, in order, each being or already transcribed. A cancelled
    /// recording lets them finish, so the shared model still unloads when idle.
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

impl Session {
    /// Decodes the latest words once a second of new audio is in.
    fn update_draft(&mut self, samples: &[i16], cx: &mut App) {
        self.draft.heard.extend_from_slice(samples);
        self.draft.unread += samples.len();
        if self.draft.unread < SAMPLE_RATE as usize || self.draft.decoding.get() {
            return;
        }
        self.draft.unread = 0;
        self.draft.decoding.set(true);
        let piece = take_draft_piece(&mut self.draft.heard);
        let settles = piece.is_some();
        let job = self.transcribe(piece.unwrap_or_else(|| self.draft.heard.clone()));
        let settled = Rc::clone(&self.draft.settled);
        let decoding = Rc::clone(&self.draft.decoding);
        let sink = self.sink.clone();
        cx.spawn(async move |cx| {
            // A failure here only costs the preview: the final decode reports its own.
            match job.await {
                Ok(Ok(text)) => {
                    let words = format!("{} {text}", settled.borrow()).trim().to_owned();
                    if settles {
                        settled.borrow_mut().clone_from(&words);
                    }
                    cx.update(|cx| sink.hypothesis(words, cx));
                }
                Ok(Err(error)) => tracing::warn!(%error, "could not draft the words so far"),
                Err(error) => tracing::warn!(%error, "could not draft the words so far"),
            }
            decoding.set(false);
        })
        .detach();
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(preload) = self.preload.take() {
            self.executor
                .spawn(Arc::clone(&self.model).unload_unused(preload));
        }
    }
}

impl RecognitionSession for Session {
    fn push_audio(&mut self, samples: &[i16], cx: &mut App) {
        // Audio is arriving, so the microphone is open.
        if let Some(asked) = self.opening.take() {
            tracing::info!(name: "hull.timing.microphone_opened",
                elapsed_ms = asked.elapsed().as_millis(),
                "the microphone opened"
            );
            self.sink.ready(cx);
        }
        self.samples.extend_from_slice(samples);
        while let Some(piece) = take_piece(&mut self.samples) {
            let job = self.transcribe(piece);
            self.pieces.push(job);
        }
        self.update_draft(samples, cx);
    }

    fn finish(&mut self, cx: &mut App) {
        // The decode owns the model from here and frees it when idle.
        self.preload = None;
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
