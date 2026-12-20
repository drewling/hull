use super::{AppDestination, AppShell};
use crate::away::AwayEvent;
use gpui::{Context, Entity, Window};

impl AppShell {
    /// Keeps the Away badge mounted for its exit when Away turns off; Reduce Motion removes it at
    /// once.
    pub(super) fn sync_away_badge(&mut self, on: bool, cx: &mut Context<Self>) {
        use gpui_component::ActiveTheme as _;

        if std::mem::replace(&mut self.away_badge_on, on) == on {
            return;
        }
        self.away_badge_leaving = (!on && !cx.reduce_motion()).then(|| {
            let exit = cx.theme().motion_tokens().duration_fast;
            cx.spawn(async move |shell, cx| {
                cx.background_executor().timer(exit).await;
                shell
                    .update(cx, |shell, cx| {
                        shell.away_badge_leaving = None;
                        cx.notify();
                    })
                    .ok(); // the shell may be gone
            })
        });
    }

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
            AwayEvent::BriefingFailed(failure) => {
                use crate::toast_stack::ToastWindowExt as _;
                let away = self.away.downgrade();
                let failure = failure.clone();
                let dismissed = std::rc::Rc::new(std::cell::Cell::new(false));
                let dismissal = dismissed.clone();
                window.push_toast(
                    crate::toast_stack::Notice::error()
                        .id::<crate::away::AwayView>()
                        .message("Couldn’t load the briefing.")
                        .with_dismiss("dismiss-away-briefing-failure")
                        .on_dismiss(move |_, _| dismissal.set(true))
                        .action(move |_, cx| {
                            let dismissed = dismissed.clone();
                            let away = away.clone();
                            let failure = failure.clone();
                            let notification = cx.weak_entity();
                            crate::components::toast_retry("retry-away-briefing").on_click(
                                move |_, window, cx| {
                                    if !dismissed.get()
                                        && away
                                            .update(cx, |away, cx| away.retry(&failure, cx))
                                            .unwrap_or(false)
                                    {
                                        notification
                                            .update(cx, |notice, cx| notice.dismiss(window, cx))
                                            .ok();
                                    }
                                },
                            )
                        }),
                    cx,
                );
            }
            AwayEvent::BriefingPageFailed(failure) => {
                if self.destination != AppDestination::AwayBriefing {
                    return;
                }
                use crate::toast_stack::ToastWindowExt as _;
                let away = self.away.downgrade();
                let dismissed = away.clone();
                let dismiss_failure = failure.clone();
                let shell = cx.weak_entity();
                let failure = failure.clone();
                window.push_toast(
                    crate::toast_stack::Notice::error()
                        .id::<crate::away::AwayPageNotice>()
                        .message("Couldn’t load more items.")
                        .with_dismiss("dismiss-away-page-failure")
                        .on_dismiss(move |_, cx| {
                            // The briefing may have closed before dismissal.
                            dismissed
                                .update(cx, |away, cx| {
                                    away.dismiss_page_failure(&dismiss_failure, cx)
                                })
                                .ok();
                        })
                        .action(move |_, _| {
                            let away = away.clone();
                            let shell = shell.clone();
                            let failure = failure.clone();
                            crate::components::toast_retry("retry-away-page").on_click(
                                move |_, window, cx| {
                                    if shell.upgrade().is_some_and(|shell| {
                                        shell.read(cx).destination == AppDestination::AwayBriefing
                                    }) && away
                                        .update(cx, |away, cx| away.retry_page(&failure, cx))
                                        .unwrap_or(false)
                                    {
                                        window.remove_toast::<crate::away::AwayPageNotice>(cx);
                                    }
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
        } else if destination == AppDestination::Settings {
            self.set_destination(destination, cx);
            self.open_settings(window, cx);
        } else {
            self.set_destination(destination, cx);
            self.sync_destination_views(window, cx);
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
        self.away.update(cx, |away, cx| away.show(window, cx));
        cx.notify();
    }
}
