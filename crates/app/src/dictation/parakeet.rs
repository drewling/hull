//! The local Parakeet recognizer behind `SpeechState`.
//!
//! ponytail: gpui-component's `speech` module replaces our capture code (microphone, resampling,
//! permission check, session fence), but it has no capture-only build: the feature also links
//! the system recognizer, which `system_fallback(false)` keeps unused so no audio leaves the Mac.
//! Drop that fallback if upstream splits capture from recognition.

use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

use gpui::{App, Context};
use gpui_component::speech::{
    RecognitionSession, SpeechError, SpeechRecognizer, SpeechSink, SpeechState,
};
use hull_voice::{ParakeetTranscriber, VoiceError, transcribe};
use tokio::runtime::Handle;

/// Transcribing a full minute can take a while, and the default wait would cut it off.
const TRANSCRIPTION_WAIT: Duration = Duration::from_secs(120);
const SAMPLE_RATE: u32 = 16_000;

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
            root,
            executor,
            loaded: Rc::default(),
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
    loaded: Rc<RefCell<Option<ParakeetTranscriber>>>,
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
            loaded: Rc::clone(&self.loaded),
        }))
    }
}

struct Session {
    samples: Vec<i16>,
    sink: SpeechSink,
    root: PathBuf,
    executor: Handle,
    loaded: Rc<RefCell<Option<ParakeetTranscriber>>>,
}

impl RecognitionSession for Session {
    fn push_audio(&mut self, samples: &[i16], _: &mut App) {
        self.samples.extend_from_slice(samples);
    }

    /// Loads the model on first use, then transcribes everything recorded in one pass.
    fn finish(&mut self, cx: &mut App) {
        let samples = std::mem::take(&mut self.samples);
        let (root, cached) = (self.root.clone(), self.loaded.borrow().clone());
        let job = self.executor.spawn(async move {
            let transcriber = match cached {
                Some(transcriber) => transcriber,
                None => ParakeetTranscriber::load(&root).await?,
            };
            let text = transcribe(&transcriber, samples, SAMPLE_RATE).await?;
            Ok::<_, VoiceError>((transcriber, text))
        });
        let (sink, loaded) = (self.sink.clone(), Rc::clone(&self.loaded));
        cx.spawn(async move |cx| {
            let outcome = job.await;
            cx.update(|cx| match outcome {
                Ok(Ok((transcriber, text))) => {
                    *loaded.borrow_mut() = Some(transcriber);
                    sink.phrase(text.as_str().to_owned(), cx);
                    sink.finish(cx);
                }
                Ok(Err(error)) => sink.error(SpeechError::recognizer(error), cx),
                Err(error) => sink.error(SpeechError::recognizer(error), cx),
            });
        })
        .detach();
    }
}
