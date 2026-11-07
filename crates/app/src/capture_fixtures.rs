use crate::fixtures::{AppScreen, AppSeat, AppSeatStatus, AppSnapshot};

#[cfg(feature = "offscreen-capture")]
use std::{cell::Cell, cell::RefCell, rc::Rc};

#[cfg(feature = "offscreen-capture")]
use gpui::{Context, Entity, Focusable, Render, Window, div, prelude::*, px};

#[cfg(feature = "offscreen-capture")]
use gpui_component::input::TextareaState;

#[cfg(feature = "offscreen-capture")]
use crate::{
    composer_pill::{
        ComposerFocusMode, ComposerPill, ComposerPillFocusHandles, ComposerPillHandlers,
        ComposerPillProps, ModelChipState,
    },
    theme::{COMPOSER_MAX_WIDTH, TITLE_SIZE, Theme},
    voice_controls::{RecordingCancelVisibility, VoiceControlState},
};

pub(crate) fn fixture_snapshot(screen: AppScreen) -> AppSnapshot {
    let seats = if matches!(screen, AppScreen::Populated | AppScreen::Disconnected) {
        realistic_fixture_seats()
    } else {
        Vec::new()
    };
    fixture_snapshot_from_seats(screen, seats)
}

fn fixture_snapshot_from_seats(screen: AppScreen, mut seats: Vec<AppSeat>) -> AppSnapshot {
    if screen == AppScreen::Disconnected {
        for seat in &mut seats {
            seat.status = AppSeatStatus::Stale;
        }
    }
    AppSnapshot {
        screen,
        project_name: if screen == AppScreen::NoProject {
            None
        } else {
            Some("Hull".to_owned())
        },
        seats,
    }
}

fn realistic_fixture_seats() -> Vec<AppSeat> {
    use AppSeatStatus::{Failed, Human, Idle, Running, Stale, Waiting};

    [
        ("seat-lead", "lead", Some("main"), Running, "12s", 0),
        (
            "seat-architect",
            "architect",
            Some("design"),
            Idle,
            "18m",
            0,
        ),
        (
            "seat-researcher",
            "researcher",
            Some("design"),
            Running,
            "40s",
            0,
        ),
        (
            "seat-designer",
            "designer",
            Some("design"),
            Waiting,
            "3m",
            0,
        ),
        ("seat-impl-core", "impl", Some("core"), Running, "4s", 2),
        ("seat-impl-core-2", "impl-2", Some("core"), Failed, "7m", 0),
        ("seat-qa", "qa", Some("core"), Running, "1m", 0),
        ("seat-impl-ui", "impl", Some("ui"), Human, "2m", 0),
        ("seat-reviewer", "reviewer", Some("review"), Idle, "1h", 0),
        (
            "seat-provider-smoke",
            "provider-smoke-20261021-a3f9",
            None,
            Stale,
            "3h",
            0,
        ),
        ("seat-docs-writer", "docs-writer", None, Idle, "2d", 0),
        (
            "seat-release-notes",
            "release-notes",
            None,
            Running,
            "22s",
            0,
        ),
    ]
    .into_iter()
    .map(|(id, name, pod, status, age, held)| AppSeat {
        id: id.to_owned(),
        name: name.to_owned(),
        current_task: None,
        pod: pod.map(str::to_owned),
        status,
        age: age.to_owned(),
        activity_detail: format!("Last active {age} ago"),
        held: Some(held),
    })
    .collect()
}

#[cfg(feature = "offscreen-capture")]
pub(crate) struct NewWorkRecordingFixture {
    editor: Entity<TextareaState>,
    focus_handles: ComposerPillFocusHandles,
}

#[cfg(feature = "offscreen-capture")]
impl NewWorkRecordingFixture {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| TextareaState::new(window, cx).placeholder("Describe the work"));
        let focus = cx.focus_handle();
        let voice_stop = cx.focus_handle();
        let focus_handles = ComposerPillFocusHandles {
            close: focus.clone(),
            project: focus.clone(),
            seat: focus.clone(),
            model: focus.clone(),
            provider_settings: focus.clone(),
            model_chip_state: Rc::new(Cell::new(ModelChipState::Ready)),
            voice: focus.clone(),
            voice_cancel: focus.clone(),
            voice_stop,
            voice_discard: focus.clone(),
            send: focus.clone(),
            examples: vec![focus.clone(); 3],
            recovery_actions: Vec::new(),
        };
        editor.read(cx).focus_handle(cx).focus(window, cx);
        Self {
            editor,
            focus_handles,
        }
    }
}

#[cfg(feature = "offscreen-capture")]
impl Render for NewWorkRecordingFixture {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(
            crate::theme::effective_appearance(window.appearance()),
            false,
        );
        let focus = self.focus_handles.project.clone();
        let pill = ComposerPill::new(ComposerPillProps {
            id_prefix: "new-work-recording-capture".to_owned(),
            title: Some("New work".to_owned()),
            show_examples: true,
            editor: self.editor.clone(),
            input_label: "Describe the work".to_owned(),
            input_size: TITLE_SIZE,
            send_label: "Send work".to_owned(),
            empty_send_label: "Send work unavailable: Write a task to start".to_owned(),
            project: Some("Hull".to_owned()),
            max_width: COMPOSER_MAX_WIDTH,
            show_schedule: false,
            show_routine: true,
            routine_selected: false,
            seat: Some("Auto".to_owned()),
            model: "Auto".to_owned(),
            model_chip_state: ModelChipState::Ready,
            model_status: None,
            reserve_model_status_line: true,
            model_choices: Vec::new(),
            model_menu_open: false,
            model_menu: Rc::new(RefCell::new(None)),
            model_menu_status: None,
            recovery_notice: None,
            error: None,
            notice: None,
            send_disabled_reason: None,
            progress: None,
            sending: false,
            model_picker_enabled: true,
            theme,
            schedule_focus: focus.clone(),
            routine_focus: focus,
            focus_handles: self.focus_handles.clone(),
            focus_mode: ComposerFocusMode::Modal,
        })
        .handlers(ComposerPillHandlers {
            voice_stop: Some(Rc::new(|_, _, _| {})),
            ..ComposerPillHandlers::default()
        })
        .voice_controls(VoiceControlState::Recording, Some("Recording".to_owned()))
        .voice_record_enabled(false)
        .recording_cancel_visibility(RecordingCancelVisibility::Hidden);

        div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.overlay_scrim)
            .occlude()
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx: &mut gpui::App| {
                cx.stop_propagation();
            })
            .child(
                div()
                    .w(px(COMPOSER_MAX_WIDTH))
                    .flex()
                    .flex_col()
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx: &mut gpui::App| {
                        cx.stop_propagation();
                    })
                    .child(pill),
            )
    }
}
