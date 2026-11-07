use super::*;
use crate::seat_view::{ControlPresentation, SeatViewTarget};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ControlAction {
    Take,
    HandBack,
}

#[derive(Clone, Debug)]
pub(super) struct SeatControlNotice {
    pub(super) target: SeatViewTarget,
    action: ControlAction,
    seat_name: String,
    message: String,
    is_error: bool,
}

impl SeatControlNotice {
    pub(super) fn belongs_to(&self, target: SeatViewTarget) -> bool {
        self.target.project == target.project && self.target.seat == target.seat
    }

    pub(super) fn belongs_to_visible_seat(
        &self,
        destination: AppDestination,
        target: Option<SeatViewTarget>,
    ) -> bool {
        destination == AppDestination::Seats && target.is_some_and(|target| self.belongs_to(target))
    }

    fn new(target: SeatViewTarget, action: ControlAction, seat_name: String) -> Self {
        let message = match action {
            ControlAction::Take => format!("Taking control of {seat_name}."),
            ControlAction::HandBack => format!("Handing control back to {seat_name}."),
        };
        Self {
            target,
            action,
            seat_name,
            message,
            is_error: false,
        }
    }

    fn update(
        &mut self,
        presentation: ControlPresentation,
        error: Option<String>,
        seat_control_chord: Option<String>,
    ) -> bool {
        let (message, is_error) = if let Some(error) = error {
            let message = match self.action {
                ControlAction::Take if presentation == ControlPresentation::TakingControl => {
                    format!("Still protecting {}. {error}", self.seat_name)
                }
                ControlAction::Take => {
                    format!("Could not take control of {}. {error}", self.seat_name)
                }
                ControlAction::HandBack => {
                    format!("Could not hand back control of {}. {error}", self.seat_name)
                }
            };
            (message, true)
        } else {
            let message = match (self.action, presentation) {
                (ControlAction::Take, ControlPresentation::TakingControl) => {
                    format!("Taking control of {}.", self.seat_name)
                }
                (ControlAction::Take, ControlPresentation::ControlReady) => {
                    seat_control_chord.map_or_else(
                        || {
                            format!(
                                "{} has finished. Use the command palette to choose Take control again.",
                                self.seat_name
                            )
                        },
                        |shortcut| {
                            format!(
                                "{} has finished. Press {shortcut} again to confirm control.",
                                self.seat_name
                            )
                        },
                    )
                }
                (ControlAction::Take, ControlPresentation::YouHaveControl) => {
                    format!("You have control of {}.", self.seat_name)
                }
                (ControlAction::Take, ControlPresentation::Blocked) => {
                    format!(
                        "Could not take control of {}. The seat remains protected.",
                        self.seat_name
                    )
                }
                (ControlAction::HandBack, ControlPresentation::HandingBack) => {
                    format!("Handing control back to {}.", self.seat_name)
                }
                (ControlAction::HandBack, ControlPresentation::Observing) => {
                    format!("Control handed back to {}.", self.seat_name)
                }
                (ControlAction::HandBack, ControlPresentation::YouHaveControl) => {
                    format!(
                        "Could not hand back control of {}. You still have control.",
                        self.seat_name
                    )
                }
                (_, ControlPresentation::Observing | ControlPresentation::ControlReady) => {
                    return false;
                }
                (ControlAction::Take, ControlPresentation::HandingBack)
                | (
                    ControlAction::HandBack,
                    ControlPresentation::TakingControl | ControlPresentation::Blocked,
                ) => return false,
            };
            let is_error = matches!(
                (self.action, presentation),
                (ControlAction::Take, ControlPresentation::Blocked)
                    | (ControlAction::HandBack, ControlPresentation::YouHaveControl)
            );
            (message, is_error)
        };

        if self.message == message && self.is_error == is_error {
            return false;
        }
        self.message = message;
        self.is_error = is_error;
        true
    }
}

pub(super) fn observe_seat_view(
    view: &Entity<SeatViewEntity>,
    cx: &mut Context<AppShell>,
) -> Subscription {
    cx.observe(view, |shell, view, cx| {
        let (target, presentation, error) = view.read(cx).control_feedback_state();
        let seat_control_chord = cx
            .try_global::<KeymapState>()
            .and_then(|state| crate::keymap::display_state_chord(ActionId::SeatControl, state));
        let updated = shell.seat_control_notice.as_mut().is_some_and(|notice| {
            if !notice.belongs_to(target) {
                return false;
            }
            notice.target = target;
            notice.update(presentation, error, seat_control_chord)
        });
        if updated {
            cx.notify();
        }
    })
}

impl AppShell {
    pub(super) fn begin_seat_control_notice(&mut self, command: PaletteCommandId) {
        let Some(target) = self.seat_view_target else {
            return;
        };
        let Some(seat_name) = self
            .selected_index
            .and_then(|index| self.snapshot.seats.get(index))
            .map(|seat| seat.name.clone())
        else {
            return;
        };
        let action = match command {
            PaletteCommandId::TakeControl => ControlAction::Take,
            PaletteCommandId::HandBackControl => ControlAction::HandBack,
            _ => return,
        };
        self.seat_control_notice = Some(SeatControlNotice::new(target, action, seat_name));
    }
}

pub(super) fn render_notice(
    notice: &SeatControlNotice,
    theme: &Theme,
    window_width: gpui::Pixels,
    shell: gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let border = if notice.is_error {
        theme.status_error
    } else {
        theme.border
    };
    let notice_width = if window_width < px(DIALOG_WIDTH + 2. * spacing::MD) {
        window_width - px(2. * spacing::MD)
    } else {
        px(DIALOG_WIDTH)
    };
    let dismiss_shell = shell;
    div()
        .absolute()
        .top(px(TITLEBAR_HEIGHT + spacing::SM))
        .right(px(spacing::MD))
        .w(notice_width)
        .flex()
        .items_center()
        .gap(px(spacing::SM))
        .px(px(spacing::MD))
        .py(px(spacing::SM))
        .rounded(px(SURFACE_RADIUS))
        .border_1()
        .border_color(border)
        .bg(theme.raised)
        .text_color(theme.text)
        .text_size(px(LABEL_SIZE))
        .child(div().min_w_0().flex_1().child(notice.message.clone()))
        .child(
            Button::new("seat-control-notice-dismiss")
                .label("Dismiss")
                .small()
                .ghost()
                .on_click(move |_, _, cx| {
                    let _ = dismiss_shell.update(cx, |shell, cx| {
                        shell.seat_control_notice = None;
                        cx.notify();
                    });
                }),
        )
}

#[cfg(test)]
mod tests {
    use super::{ControlAction, SeatControlNotice};
    use crate::seat_view::ControlPresentation;

    #[test]
    fn takeover_feedback_distinguishes_drained_confirmation_from_failure() {
        let mut notice = SeatControlNotice::new(
            crate::seat_view::SeatViewTarget {
                project: hull_core::ProjectId::new(),
                seat: hull_core::SeatId::new(),
                epoch: 1,
            },
            ControlAction::Take,
            "Builder".to_owned(),
        );

        let keymap_directory = tempfile::tempdir().expect("temporary keymap directory");
        let mut keymap =
            crate::keymap::KeymapState::with_path(keymap_directory.path().join("keymap.json"));
        keymap
            .set(
                crate::keymap::ActionId::SeatControl,
                Some("ctrl-alt-k".to_owned()),
            )
            .expect("custom seat-control shortcut");
        let shortcut =
            crate::keymap::display_state_chord(crate::keymap::ActionId::SeatControl, &keymap);
        assert!(notice.update(ControlPresentation::ControlReady, None, shortcut.clone()));
        assert!(notice.message.contains("has finished"));
        assert!(
            notice
                .message
                .contains(shortcut.as_deref().expect("configured shortcut"))
        );
        assert!(notice.message.contains("confirm control"));
        assert!(!notice.is_error);

        keymap
            .set(crate::keymap::ActionId::SeatControl, None)
            .expect("disable seat-control shortcut");
        let shortcut =
            crate::keymap::display_state_chord(crate::keymap::ActionId::SeatControl, &keymap);
        assert!(notice.update(ControlPresentation::ControlReady, None, shortcut));
        assert!(notice.message.contains("command palette"));
        assert!(!notice.message.contains("⌘⇧T"));

        assert!(notice.update(
            ControlPresentation::TakingControl,
            Some("Could not check whether Builder has finished. Retrying.".to_owned()),
            None,
        ));
        assert!(notice.message.contains("Still protecting Builder"));
        assert!(notice.message.contains("Retrying"));
        assert!(notice.is_error);

        assert!(notice.update(
            ControlPresentation::Blocked,
            Some("Hull is busy".to_owned()),
            None,
        ));
        assert!(notice.message.contains("Could not take control of Builder"));
        assert!(notice.message.contains("Hull is busy"));
        assert!(notice.is_error);
    }

    #[test]
    fn handback_feedback_reports_success_after_runtime_releases_control() {
        let target = crate::seat_view::SeatViewTarget {
            project: hull_core::ProjectId::new(),
            seat: hull_core::SeatId::new(),
            epoch: 1,
        };
        let mut notice =
            SeatControlNotice::new(target, ControlAction::HandBack, "Builder".to_owned());

        assert!(notice.belongs_to(crate::seat_view::SeatViewTarget { epoch: 2, ..target }));
        assert!(notice.belongs_to_visible_seat(super::super::AppDestination::Seats, Some(target)));
        assert!(
            !notice
                .belongs_to_visible_seat(super::super::AppDestination::ProjectHome, Some(target))
        );
        assert!(!notice.belongs_to_visible_seat(
            super::super::AppDestination::Seats,
            Some(crate::seat_view::SeatViewTarget {
                project: hull_core::ProjectId::new(),
                ..target
            })
        ));
        assert!(!notice.belongs_to_visible_seat(
            super::super::AppDestination::Seats,
            Some(crate::seat_view::SeatViewTarget {
                seat: hull_core::SeatId::new(),
                ..target
            })
        ));
        assert_eq!(notice.message, "Handing control back to Builder.");
        assert!(!notice.update(ControlPresentation::HandingBack, None, None));
        assert!(notice.update(ControlPresentation::Observing, None, None));
        assert_eq!(notice.message, "Control handed back to Builder.");
        assert!(!notice.is_error);
    }

    #[test]
    fn failed_handback_notice_keeps_ownership_feedback() {
        let target = crate::seat_view::SeatViewTarget {
            project: hull_core::ProjectId::new(),
            seat: hull_core::SeatId::new(),
            epoch: 1,
        };
        let mut notice =
            SeatControlNotice::new(target, ControlAction::HandBack, "Builder".to_owned());

        assert!(notice.update(
            ControlPresentation::YouHaveControl,
            Some(
                "Could not hand back control. You still have control of this seat. The request failed."
                    .to_owned(),
            ),
            None,
        ));
        assert!(
            notice
                .message
                .contains("Could not hand back control of Builder")
        );
        assert!(
            notice
                .message
                .contains("You still have control of this seat")
        );
        assert!(notice.message.contains("The request failed"));
        assert!(notice.is_error);
    }
}
