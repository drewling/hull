use super::{AppDestination, AppShell};
use crate::away::AwayEvent;
use gpui::{Context, Entity, Window};

impl AppShell {
    pub(super) fn on_away_event(
        &mut self,
        _: &Entity<crate::away::AwayView>,
        event: &AwayEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            AwayEvent::ShowBriefing => self.open_away_briefing(window, cx),
            AwayEvent::Dismissed => self.dismiss_away_briefing(window, cx),
            AwayEvent::BriefingFailed => {
                use crate::theme::ActiveHullTheme as _;
                use gpui::{prelude::*, px};
                use gpui_component::{WindowExt as _, button::Button};
                let away = self.away.downgrade();
                window.push_notification(
                    gpui_component::notification::Notification::new()
                        .id::<crate::away::AwayView>()
                        .message("Couldn’t load the briefing.")
                        .h(px(crate::theme::ERROR_TOAST_HEIGHT))
                        .bg(cx.hull_theme().bg)
                        .action(move |_, _, cx| {
                            let away = away.clone();
                            let notification = cx.weak_entity();
                            Button::new("retry-away-briefing").label("Retry").on_click(
                                move |_, window, cx| {
                                    notification
                                        .update(cx, |notice, cx| notice.dismiss(window, cx))
                                        .ok();
                                    away.update(cx, |away, cx| away.retry(cx)).ok();
                                },
                            )
                        }),
                    cx,
                );
            }
            AwayEvent::OpenDecision { project, decision } => {
                self.open_inbox_decision(*project, *decision, window, cx);
            }
            AwayEvent::OpenProject { id, name } => {
                self.switch_project(*id, name.clone(), false, cx)
            }
        }
    }

    pub(super) fn dismiss_away_briefing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let destination = self
            .away_return_destination
            .take()
            .unwrap_or(AppDestination::ProjectHome);
        let focus_before_dismiss = window.focused(cx);
        let return_focus = self
            .away_return_focus
            .take()
            .unwrap_or_else(|| self.main_content_focus.clone());
        if destination == AppDestination::HullConversation {
            self.open_hull_conversation(window, cx);
        } else {
            self.set_destination(destination, cx);
        }
        cx.on_next_frame(window, move |shell, window, cx| {
            let focus_unchanged = window
                .focused(cx)
                .is_none_or(|focused| Some(focused) == focus_before_dismiss);
            if shell.destination == destination && focus_unchanged {
                return_focus.focus(window, cx);
            }
        });
    }

    pub(crate) fn open_away_briefing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.destination != AppDestination::AwayBriefing {
            self.away_return_focus = window.focused(cx);
        }
        self.set_destination(AppDestination::AwayBriefing, cx);
        self.away.update(cx, |away, cx| away.show(cx));
        cx.notify();
    }
}
