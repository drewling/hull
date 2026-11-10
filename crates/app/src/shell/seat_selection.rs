use super::*;

impl AppShell {
    /// A different seat gets a fresh view, so results still in flight for the old one are dropped
    /// with it. The same seat gets its latest data.
    pub(super) fn sync_seat_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected_id = self
            .selected_index
            .and_then(|index| self.snapshot.seats.get(index))
            .map(|seat| seat.id.as_str());
        let seat = selected_id.and_then(|id| {
            self.runtime_seats
                .iter()
                .find(|seat| seat.seat.to_string() == id)
                .cloned()
        });
        let (Some(host), Some(data), Some(seat)) =
            (self.host_runtime_data(), self.runtime_data.clone(), seat)
        else {
            return;
        };
        let role = self
            .project_home
            .as_ref()
            .and_then(|home| home.role_for_seat(seat.project, seat.seat))
            .map(str::to_owned);
        let target = SeatViewTarget {
            project: Some(seat.project),
            seat: seat.seat,
        };
        let same_target = self.seat_view_target == Some(target);
        self.seat_view_target = Some(target);
        let view = match self.seat_view.clone().filter(|_| same_target) {
            Some(view) => {
                if view.read(cx).seat() != Some(&seat) {
                    if let Err(error) = view.update(cx, |view, cx| {
                        view.set_target(host, target, Some((data, seat)), window, cx)
                    }) {
                        self.new_work_notice = Some(error.to_owned());
                        return;
                    }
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
