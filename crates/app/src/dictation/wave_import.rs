use gpui::PathPromptOptions;
use hull_core::TranscriptText;
use hull_voice::{VoiceError, WaveImportError, transcribe_wave};
use tokio_util::sync::CancellationToken;

use super::*;

impl Dictation {
    pub(crate) fn select_wave(
        &mut self,
        root: PathBuf,
        executor: tokio::runtime::Handle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_active(cx) {
            return;
        }
        if self.model_missing {
            window.dispatch_action(Box::new(crate::keymap::OpenVoiceSettings), cx);
            return;
        }
        let editor = self.editor.read(cx);
        self.pinned = Some((editor.selected_range(), editor.value().to_string()));
        self.message = None;
        self.notice = None;
        let response = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Transcribe".into()),
        });
        let cancellation = CancellationToken::new();
        let guard = cancellation.clone().drop_guard();
        let task = cx.spawn_in(window, async move |entity, cx| {
            let result = match response.await {
                Ok(Ok(Some(paths))) => match paths.into_iter().next() {
                    Some(path) => executor
                        .spawn(transcribe_wave(root, path, cancellation))
                        .await
                        .map_err(|_| "Could not transcribe this WAV file.".to_owned())
                        .and_then(|result| result.map_err(import_error))
                        .map(Some),
                    None => Ok(None),
                },
                Ok(Ok(None)) => Ok(None),
                _ => Err("Could not open the audio file picker.".to_owned()),
            };
            cx.update(|window, cx| {
                entity
                    .update(cx, |dictation, cx| {
                        dictation.finish_wave(result, window, cx)
                    })
                    .ok();
            })
            .ok();
        });
        self.wave_import = Some((guard, task));
        cx.notify();
    }

    fn finish_wave(
        &mut self,
        result: Result<Option<TranscriptText>, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Finishing after cancellation or target change must not touch the new draft.
        if self.wave_import.take().is_none() {
            return;
        }
        match result {
            Ok(Some(text)) => {
                let editor = self.editor.read(cx);
                if self.pinned.as_ref().is_some_and(|(selection, before)| {
                    editor.value().as_str() == before && editor.selected_range() == *selection
                }) {
                    self.insert(text.as_str(), window, cx);
                } else {
                    self.pinned = None;
                    self.message =
                        Some("The composer changed. Choose the audio file again.".to_owned());
                }
            }
            Ok(None) => self.pinned = None,
            Err(message) => {
                self.pinned = None;
                self.message = Some(message);
            }
        }
        cx.notify();
    }
}

fn import_error(error: WaveImportError) -> String {
    match error {
        WaveImportError::Voice(VoiceError::ModelMissing) => MODEL_MISSING_MESSAGE.to_owned(),
        WaveImportError::Voice(_) => {
            "Could not transcribe this WAV file with the local model.".to_owned()
        }
        error => error.to_string(),
    }
}
