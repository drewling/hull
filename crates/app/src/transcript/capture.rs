//! Simulated activity for isolated offscreen visual evidence, never a model/tool execution.

use gpui::{Context, Global};
use hull_core::{ArtifactRef, ContentHash, MessageId, ProjectRelativePath};
use hull_runtime::{ToolActivityPhase, ToolActivitySnapshot};

use super::{
    AttemptId, ContentBlock, Message, Role, RunId, TranscriptMessageBlock, TranscriptPageLoadState,
    TranscriptView, UndoPhase,
};

#[derive(Clone, Copy)]
pub(crate) struct LoaderCapture {
    state: State,
    pub(crate) reduced_motion: bool,
}

impl Global for LoaderCapture {}

#[derive(Clone, Copy)]
enum State {
    Working,
    Tool,
    WorkingThenFinished,
}

impl LoaderCapture {
    // Only called by OffscreenCapture after its scenario configuration has been read.
    // main rejects that configuration unless the launch uses isolated scratch storage.
    pub(crate) fn from_env() -> Result<Option<Self>, String> {
        let Some(value) = std::env::var_os("HULL_CAPTURE_LOADER_ACTIVITY") else {
            return Ok(None);
        };
        let state =
            match value.to_str() {
                Some("working") => State::Working,
                Some("tool") => State::Tool,
                Some("working-then-finished") => State::WorkingThenFinished,
                _ => return Err(
                    "HULL_CAPTURE_LOADER_ACTIVITY must be working, tool, or working-then-finished"
                        .to_owned(),
                ),
            };
        Ok(Some(Self {
            state,
            reduced_motion: std::env::var("HULL_CAPTURE_LOADER_REDUCED_MOTION")
                .is_ok_and(|value| value == "1"),
        }))
    }
}

pub(super) fn install(view: &mut TranscriptView, cx: &mut Context<TranscriptView>) -> bool {
    let Some(config) = cx.try_global::<LoaderCapture>().copied() else {
        return false;
    };
    let Ok(path) = ProjectRelativePath::new("capture-only/simulated-user-message.json") else {
        return false;
    };
    let run = RunId::new();
    let attempt = AttemptId::new();
    view.run = Some(run);
    view.history_lookup_allowed = false;
    view.page_load_state = TranscriptPageLoadState::Loaded;
    view.error = None;
    view.undo_phase = UndoPhase::Disabled;
    // This in-memory user input only gives the real inline status its normal transcript
    // context. No artifact is written and no assistant output or tool result is invented.
    view.blocks = vec![TranscriptMessageBlock {
        sequence: 1,
        artifact: ArtifactRef {
            path,
            content_hash: ContentHash::sha256(b"hi"),
            media_type: Some("application/json".to_owned()),
        },
        message: Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "hi".to_owned(),
            }],
        ),
    }];
    view.list.reset(view.blocks.len());
    let snapshot = ToolActivitySnapshot {
        run,
        attempt,
        sequence: 1,
        active_call_count: usize::from(matches!(config.state, State::Tool)),
        phase: if matches!(config.state, State::Tool) {
            ToolActivityPhase::Active
        } else {
            ToolActivityPhase::Pending
        },
    };
    let target = view.target;
    let generation = view.tool_activity_generation;
    view.apply_tool_activity_snapshot(target, run, generation, snapshot.clone(), cx);
    if matches!(config.state, State::WorkingThenFinished) {
        cx.spawn(async move |view, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(3))
                .await;
            let _ = view.update(cx, |view, cx| {
                view.apply_tool_activity_snapshot(
                    target,
                    run,
                    generation,
                    ToolActivitySnapshot {
                        sequence: 2,
                        active_call_count: 0,
                        phase: ToolActivityPhase::Finished,
                        ..snapshot
                    },
                    cx,
                );
            });
        })
        .detach();
    }
    true
}
