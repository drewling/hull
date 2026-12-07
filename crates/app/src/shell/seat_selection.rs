use super::*;

impl AppShell {
    pub(crate) fn owns_active_conversation(&self, id: gpui::EntityId, cx: &gpui::App) -> bool {
        match self.destination {
            AppDestination::HullConversation => self
                .hull_conversation
                .as_ref()
                .is_some_and(|view| view.entity_id() == id),
            AppDestination::Seats => self
                .active_seat_view(cx)
                .is_some_and(|view| view.entity_id() == id),
            _ => false,
        }
    }

    pub(super) fn active_seat_view(&self, cx: &gpui::App) -> Option<&Entity<SeatViewEntity>> {
        if self.destination != AppDestination::Seats {
            return None;
        }
        let selected = self.snapshot.seats.get(self.selected_index?)?;
        self.seat_view.as_ref().filter(|view| {
            let target = view.read(cx).target();
            target.project == Some(selected.project) && target.seat == selected.seat
        })
    }

    pub(super) fn active_conversation_view(
        &self,
        cx: &gpui::App,
    ) -> Option<&Entity<SeatViewEntity>> {
        match self.destination {
            AppDestination::HullConversation => self.hull_conversation.as_ref(),
            AppDestination::Seats => self.active_seat_view(cx),
            _ => None,
        }
    }

    /// A different seat gets a fresh view, so results still in flight for the old one are dropped
    /// with it. The same seat gets its latest data.
    pub(super) fn sync_seat_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let seat = self
            .selected_index
            .and_then(|index| self.snapshot.seats.get(index))
            .cloned();
        let (Some(host), Some(data), Some(seat)) =
            (self.host_runtime_data(), self.runtime_data.clone(), seat)
        else {
            return;
        };
        let (_role, pod_name) = self
            .project_home
            .as_ref()
            .map_or((None, None), |home| home.header_details_for_seat(&seat));
        let is_project_lead = self
            .project_home
            .as_ref()
            .filter(|home| home.project == seat.project)
            .and_then(|home| match &home.lead_designation {
                crate::project_home::ProjectHomeSection::Ready(designation) => Some(
                    designation.state == hull_core::ProjectLeadState::Designated
                        && designation.seat == Some(seat.seat),
                ),
                _ => None,
            });
        let target = SeatViewTarget {
            project: Some(seat.project),
            seat: seat.seat,
        };
        let view = match self
            .seat_view
            .clone()
            .filter(|view| view.read(cx).target() == target)
        {
            Some(view) => {
                if view.read(cx).seat() != Some(&seat)
                    && let Err(error) = view.update(cx, |view, cx| {
                        view.set_target(host, target, Some((data, seat)), window, cx)
                    })
                {
                    self.new_work_notice = Some(error.to_owned());
                    return;
                }
                view
            }
            None => {
                let refresh_project_home = std::rc::Rc::new(cx.listener(|shell, _, _, cx| {
                    shell.request_project_home_load(cx);
                }));
                let view = match SeatViewEntity::new(host, target, Some((data, seat)), window, cx) {
                    Ok(view) => view,
                    Err(error) => {
                        self.new_work_notice = Some(error.to_owned());
                        return;
                    }
                };
                view.update(cx, |view, _| {
                    view.set_refresh_project_home(Some(refresh_project_home))
                });
                cx.subscribe(&view, |shell, view, event, cx| {
                    if matches!(
                        event,
                        crate::seat_view::SeatViewEvent::FileBrowserVisibilityChanged
                    ) && shell.seat_view.as_ref() == Some(&view)
                    {
                        cx.notify();
                    }
                })
                .detach();
                if let Some(previous) = self.seat_view.replace(view.clone()) {
                    previous.update(cx, |view, cx| view.set_active(false, cx));
                }
                view
            }
        };
        view.update(cx, |view, cx| {
            view.set_header_details(pod_name, cx);
            view.set_project_lead(is_project_lead, cx);
        });
    }
}
