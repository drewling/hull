use crate::fixtures::{AppScreen, AppSeat, AppSeatStatus, AppSnapshot};

#[cfg(feature = "offscreen-capture")]
use gpui::{Context, Entity, Focusable, Render, Window, div, prelude::*, px};

#[cfg(feature = "offscreen-capture")]
use gpui_component::input::TextareaState;

#[cfg(feature = "offscreen-capture")]
use crate::{
    composer_pill::{Composer, ComposerConfig, ComposerFocusMode, ComposerStatus, ModelChipState},
    theme::{ActiveHullTheme as _, COMPOSER_MAX_WIDTH, TITLE_SIZE},
    voice_controls::VoiceControlState,
};

pub(crate) fn fixture_snapshot(screen: AppScreen) -> AppSnapshot {
    let seats = if screen == AppScreen::Populated {
        realistic_fixture_seats()
    } else {
        Vec::new()
    };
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
    use AppSeatStatus::{Failed, Idle, Running, Stale, Waiting};

    [
        ("seat-lead", "lead", Some("main"), Running, "12s"),
        ("seat-architect", "architect", Some("design"), Idle, "18m"),
        (
            "seat-researcher",
            "researcher",
            Some("design"),
            Running,
            "40s",
        ),
        ("seat-designer", "designer", Some("design"), Waiting, "3m"),
        ("seat-impl-core", "impl", Some("core"), Running, "4s"),
        ("seat-impl-core-2", "impl-2", Some("core"), Failed, "7m"),
        ("seat-qa", "qa", Some("core"), Running, "1m"),
        ("seat-impl-ui", "impl", Some("ui"), Idle, "2m"),
        ("seat-reviewer", "reviewer", Some("review"), Idle, "1h"),
        (
            "seat-provider-smoke",
            "provider-smoke-20261021-a3f9",
            None,
            Stale,
            "3h",
        ),
        ("seat-docs-writer", "docs-writer", None, Idle, "2d"),
        ("seat-release-notes", "release-notes", None, Running, "22s"),
    ]
    .into_iter()
    .map(|(id, name, pod, status, age)| AppSeat {
        id: id.to_owned(),
        name: name.to_owned(),
        current_task: None,
        pod: pod.map(str::to_owned),
        status,
        age: age.to_owned(),
        activity_detail: format!("Last active {age} ago"),
    })
    .collect()
}

#[cfg(feature = "offscreen-capture")]
pub(crate) struct NewWorkRecordingFixture {
    composer: Entity<Composer>,
}

#[cfg(feature = "offscreen-capture")]
impl NewWorkRecordingFixture {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| TextareaState::new(window, cx).placeholder("Describe the work"));
        editor.read(cx).focus_handle(cx).focus(window, cx);
        let composer = cx.new(|cx| {
            let mut composer = Composer::new(
                ComposerConfig {
                    id_prefix: "new-work-recording-capture",
                    title: Some("New work"),
                    show_examples: true,
                    input_size: TITLE_SIZE,
                    send_label: "Send work",
                    empty_send_label: "Send work unavailable: Write a task to start",
                    max_width: COMPOSER_MAX_WIDTH,
                    show_routine: true,
                    show_schedule: false,
                    retry_button: false,
                    show_model_chip: true,
                    provider_sign_in: false,
                    reserve_model_status_line: true,
                    focus_mode: ComposerFocusMode::Modal,
                },
                editor,
                cx,
            );
            composer.set_status(
                ComposerStatus {
                    input_label: "Describe the work".to_owned(),
                    project: Some("Hull".to_owned()),
                    seat: Some("Auto".to_owned()),
                    model: "Auto".to_owned(),
                    model_chip_state: ModelChipState::Ready,
                    voice_state: VoiceControlState::Recording,
                    voice_status: Some("Recording".to_owned()),
                    recording_cancel_hidden: true,
                    ..ComposerStatus::default()
                },
                cx,
            );
            composer
        });
        Self { composer }
    }
}

#[cfg(feature = "offscreen-capture")]
impl Render for NewWorkRecordingFixture {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        let title = self
            .composer
            .update(cx, |composer, cx| composer.title_row(window, cx));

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
                    .children(title)
                    .child(self.composer.clone()),
            )
    }
}
