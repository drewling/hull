use crate::view_model::{RosterAvailability, SeatRoster};
use hull_core::{
    AttentionReason, ExecutionState, LastActivity, PodId, ProjectId, SeatAttention, SeatId,
    SeatView, Timestamp, UsageSubject, UsageTotals, ViewError,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CaptureState {
    NoProject,
    Loading,
    LoadError,
    NoSeats,
    Populated,
}

#[cfg(feature = "offscreen-capture")]
use gpui::{Context, Entity, Focusable, Render, Window, div, prelude::*, px};

#[cfg(feature = "offscreen-capture")]
use gpui_component::input::TextareaState;

#[cfg(feature = "offscreen-capture")]
use crate::{
    composer_pill::{Composer, ComposerConfig, ComposerFocusMode, ComposerStatus, ModelChipState},
    theme::{ActiveHullTheme as _, COMPOSER_MAX_WIDTH, TITLE_SIZE},
};

pub(crate) fn fixture_snapshot(state: CaptureState) -> SeatRoster {
    SeatRoster {
        availability: match state {
            CaptureState::Loading => RosterAvailability::Loading,
            CaptureState::LoadError => RosterAvailability::Unavailable,
            _ => RosterAvailability::Available,
        },
        project_name: (state != CaptureState::NoProject).then(|| "Hull".to_owned()),
        seats: if state == CaptureState::Populated {
            realistic_fixture_seats()
        } else {
            Vec::new()
        },
    }
}

fn realistic_fixture_seats() -> Vec<SeatView> {
    use AttentionReason::{Failed, Stale, Waiting};
    let project = ProjectId::from_uuid(uuid::Uuid::from_u128(100));
    [
        ("lead", Some(1), true, None, 12),
        ("architect", Some(2), false, None, 1080),
        ("researcher", Some(2), true, None, 40),
        ("designer", Some(2), false, Some(Waiting), 180),
        ("impl", Some(3), true, None, 4),
        ("impl-2", Some(3), false, Some(Failed), 420),
        ("qa", Some(3), true, None, 60),
        ("impl", Some(4), false, None, 120),
        ("reviewer", Some(5), false, None, 3600),
        (
            "provider-smoke-20261021-a3f9",
            None,
            false,
            Some(Stale),
            10800,
        ),
        ("docs-writer", None, false, None, 172800),
        ("release-notes", None, true, None, 22),
    ]
    .into_iter()
    .zip(1_u128..)
    .map(|((name, pod, running, attention, age), index)| {
        let seat = SeatId::from_uuid(uuid::Uuid::from_u128(index));
        SeatView {
            project,
            seat,
            pod: Ok(pod.map(|id| PodId::from_uuid(uuid::Uuid::from_u128(id)))),
            display_name: name.to_owned(),
            execution: if running {
                ExecutionState::Running
            } else {
                ExecutionState::Idle
            },
            attention: attention.map_or(SeatAttention::None, |reason| {
                SeatAttention::NeedsAttention { reason }
            }),
            current_task: Ok(None),
            current_run: Ok(None),
            route_label: Err(ViewError::Unknown),
            last_activity: LastActivity::At(
                Timestamp::from_utc(
                    Timestamp::now().as_utc() - jiff::SignedDuration::from_secs(age),
                )
                .unwrap_or_else(Timestamp::now),
            ),
            usage: UsageTotals::empty(UsageSubject::Seat(seat)),
        }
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
                None,
                cx,
            );
            composer.set_status(
                ComposerStatus {
                    input_label: "Describe the work".to_owned(),
                    project: Some("Hull".to_owned()),
                    seat: Some("Auto".to_owned()),
                    model: "Auto".to_owned(),
                    model_chip_state: ModelChipState::Ready,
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
