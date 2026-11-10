use super::*;

impl AppShell {
    pub(super) fn selected_runtime_seat(&self) -> Option<&hull_core::SeatView> {
        let seat_id = self.snapshot.seats.get(self.selected_index?)?.id.as_str();
        self.runtime_seats
            .iter()
            .find(|seat| seat.seat.to_string() == seat_id)
    }

    /// Runs after every shell state change and before the next render, so `render` only reads.
    pub(super) fn sync_window_state(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings_title = self.destination == AppDestination::Settings;
        if self.window_title_is_settings != settings_title {
            window.set_window_title(if settings_title { "Settings" } else { "Hull" });
            self.window_title_is_settings = settings_title;
        }
        self.sync_seat_view(window, cx);
    }

    /// A different seat gets a fresh view, so results still in flight for the old one are dropped
    /// with it. The same seat gets its latest data.
    pub(super) fn sync_seat_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(data), Some(seat)) = (
            self.runtime_data.clone(),
            self.selected_runtime_seat().cloned(),
        ) else {
            return;
        };
        let role = self
            .project_home
            .as_ref()
            .and_then(|home| home.role_for_seat(seat.project, seat.seat))
            .map(str::to_owned);
        let target = SeatViewTarget {
            project: seat.project,
            seat: seat.seat,
        };
        let same_target = self.seat_view_target == Some(target);
        self.seat_view_target = Some(target);
        let view = match self.seat_view.clone().filter(|_| same_target) {
            Some(view) => {
                if view.read(cx).seat() != &seat {
                    view.update(cx, |view, cx| {
                        view.set_target(data, target, seat, window, cx)
                    });
                }
                view
            }
            None => {
                let refresh_project_home = std::rc::Rc::new(cx.listener(|shell, _, _, cx| {
                    shell.request_project_home_load(cx);
                }));
                let view = cx.new(|cx| {
                    SeatViewEntity::new(data, Some(refresh_project_home), target, seat, window, cx)
                });
                self.seat_view = Some(view.clone());
                view
            }
        };
        view.update(cx, |view, cx| view.set_role(role, cx));
        if let Some(started) = self.pending_run_stream.take_if(|pending| {
            pending.run.project == target.project && pending.run.owner == target.seat
        }) {
            view.update(cx, |view, cx| {
                view.attach_started_run(started.run, started.authored_message, cx);
            });
        }
    }
}
