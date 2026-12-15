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

    /// Opens a seat of the current project, scrolled to `task`'s prompt when given.
    pub(super) fn open_seat(
        &mut self,
        seat: hull_core::SeatId,
        task: Option<hull_core::TaskId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self
            .snapshot
            .seats
            .iter()
            .position(|item| item.seat == seat)
        else {
            if task.is_some() {
                Self::show_seat_notice("That seat is no longer available.", window, cx);
            }
            return;
        };
        self.selected_index = Some(index);
        self.started_seat_to_select = None;
        self.rail_index = index;
        self.set_destination(AppDestination::Seats, cx);
        self.sync_seat_view(window, cx);
        if let Some(task) = task
            && let Some(view) = self.active_seat_view(cx).cloned()
        {
            view.update(cx, |view, cx| view.reveal_prompt(task, cx));
        }
        cx.notify();
    }

    /// Opens the seat that delivered a result at that result, keeping it as context for the
    /// next message.
    pub(super) fn follow_up_result(
        &mut self,
        seat: hull_core::SeatId,
        follow_up: crate::seat_view::ResultFollowUp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_seat(seat, Some(follow_up.task), window, cx);
        if let Some(view) = self
            .active_seat_view(cx)
            .filter(|view| view.read(cx).target().seat == seat)
            .cloned()
        {
            view.update(cx, |view, cx| view.follow_up_on(follow_up, window, cx));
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
        let lead = self
            .project_home
            .as_ref()
            .filter(|home| home.project == seat.project)
            .and_then(|home| match &home.lead_designation {
                crate::project_home::ProjectHomeSection::Ready(designation) => Some(
                    designation
                        .seat
                        .filter(|_| designation.state == hull_core::ProjectLeadState::Designated),
                ),
                _ => None,
            });
        let is_project_lead = lead.map(|lead| lead == Some(seat.seat));
        if let Some(tiles) = &self.team_tiles {
            let roster: Vec<_> = self
                .snapshot
                .seats
                .iter()
                .filter(|item| item.project == seat.project)
                .cloned()
                .collect();
            let selected = seat.seat;
            let tile_host = host.clone();
            tiles.update(cx, |tiles, cx| {
                tiles.set_roster(tile_host, &roster, lead.flatten(), selected, cx);
            });
        }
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
                let transcript = self
                    .team_tiles
                    .as_ref()
                    .and_then(|tiles| tiles.read(cx).transcript(target.seat));
                let view = match SeatViewEntity::new_with_transcript(
                    host,
                    target,
                    Some((data, seat)),
                    transcript,
                    window,
                    cx,
                ) {
                    Ok(view) => view,
                    Err(error) => {
                        self.new_work_notice = Some(error.to_owned());
                        return;
                    }
                };
                view.update(cx, |view, cx| {
                    view.set_refresh_project_home(Some(refresh_project_home));
                    if let Some((tabs, _)) = self.seat_terminals.get(&target) {
                        view.restore_terminal(tabs.clone(), window, cx);
                    }
                });
                cx.subscribe_in(&view, window, |shell, view, event, window, cx| {
                    let target = view.read(cx).target();
                    match event {
                        crate::seat_view::SeatViewEvent::TerminalOpened(tabs) => {
                            let exited = cx.subscribe(
                                tabs,
                                move |shell, _, _: &crate::seat_view::TerminalExited, _| {
                                    shell.seat_terminals.remove(&target);
                                },
                            );
                            shell.seat_terminals.insert(target, (tabs.clone(), exited));
                        }
                        crate::seat_view::SeatViewEvent::TerminalClosed => {
                            shell.seat_terminals.remove(&target);
                        }
                        _ if shell.seat_view.as_ref() != Some(view) => {}
                        crate::seat_view::SeatViewEvent::FileBrowserVisibilityChanged => {
                            cx.notify();
                        }
                        crate::seat_view::SeatViewEvent::OpenSeat {
                            project,
                            seat,
                            task,
                        } => shell.open_handoff(*project, *seat, *task, window, cx),
                        crate::seat_view::SeatViewEvent::Back => {
                            shell.return_from_handoff(window, cx);
                        }
                        crate::seat_view::SeatViewEvent::ToggleTeamChats => {
                            shell.toggle_team_chats(window, cx);
                        }
                        crate::seat_view::SeatViewEvent::OpenFolder => {}
                    }
                })
                .detach();
                if self
                    .handoff_return
                    .as_ref()
                    .is_some_and(|handoff| handoff.opened != target)
                {
                    self.handoff_return = None;
                }
                cx.observe(&view, |shell, view, cx| {
                    if shell.outgoing_seat_view.is_some()
                        && shell.seat_view.as_ref() == Some(&view)
                        && view.read(cx).is_history_settled(cx)
                    {
                        shell.outgoing_seat_view = None;
                        cx.notify();
                    }
                })
                .detach();
                if let Some(previous) = self.seat_view.replace(view.clone()) {
                    if self.team_tiles.is_some() {
                        // The split around the shared grid stays; the old file shuts inside it.
                        SeatViewEntity::hand_file_viewer(&previous, &view, cx);
                    }
                    previous.update(cx, |view, cx| view.set_active(false, cx));
                    // Keep the last fully drawn view; a half-loaded one is no better than the new one.
                    // Tiled chats keep their transcripts, so the new recipient shows at once.
                    if self.team_tiles.is_none()
                        && self.outgoing_seat_view.is_none()
                        && previous.read(cx).is_history_settled(cx)
                    {
                        self.outgoing_seat_view = Some(previous);
                    }
                }
                view
            }
        };
        let handoff = self
            .handoff_return
            .as_mut()
            .filter(|handoff| handoff.opened == target);
        let back_to = handoff.as_ref().map(|handoff| handoff.back_label.clone());
        let reveal = handoff.and_then(|handoff| handoff.task.take());
        view.update(cx, |view, cx| {
            view.set_team_tiles(self.team_tiles.clone(), cx);
            view.set_header_details(pod_name, cx);
            view.set_project_lead(is_project_lead, cx);
            view.set_back_to(back_to, cx);
            if let Some(task) = reveal {
                view.reveal_prompt(task, cx);
            }
        });
    }

    /// Switches the open seat's chat between itself and the project's tiled seat chats.
    pub(super) fn toggle_team_chats(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.active_seat_view(cx).map(|view| view.read(cx).target()) else {
            return;
        };
        if let Some(tiles) = &self.team_tiles {
            tiles.update(cx, |tiles, cx| tiles.set_leaving(!tiles.is_leaving(), cx));
        } else {
            let (Some(host), Some(project)) = (self.host_runtime_data(), target.project) else {
                return;
            };
            let tiles =
                cx.new(|cx| crate::seat_view::TeamTiles::new(host, project, target.seat, cx));
            cx.subscribe_in(
                &tiles,
                window,
                |shell, _, crate::seat_view::SelectSeat(seat), window, cx| {
                    shell.open_seat(*seat, None, window, cx);
                },
            )
            .detach();
            cx.subscribe_in(
                &tiles,
                window,
                |shell, _, crate::seat_view::TilesLeft, window, cx| {
                    shell.team_tiles = None;
                    shell.sync_seat_view(window, cx);
                    cx.notify();
                },
            )
            .detach();
            self.team_tiles = Some(tiles);
            self.outgoing_seat_view = None;
        }
        self.sync_seat_view(window, cx);
        // Typing after the toggle reaches the selected seat, not the toolbar button.
        if let Some(view) = self.active_seat_view(cx).cloned() {
            view.update(cx, |view, cx| view.focus_composer(window, cx));
        }
        cx.notify();
    }

    /// Opens a handoff's recipient at the prompt it created, keeping the sender's chat so Back
    /// returns to the same place.
    pub(super) fn open_handoff(
        &mut self,
        project: Option<hull_core::ProjectId>,
        seat: hull_core::SeatId,
        task: Option<hull_core::TaskId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let back = match self.destination {
            AppDestination::HullConversation => None,
            AppDestination::Seats => {
                let Some(view) = self.active_seat_view(cx).cloned() else {
                    return;
                };
                self.seat_view = None;
                view.update(cx, |view, cx| view.set_active(false, cx));
                Some(view)
            }
            _ => return,
        };
        let back_label = back
            .as_ref()
            .and_then(|view| view.read(cx).seat().map(|seat| seat.display_name.clone()))
            .unwrap_or_else(|| "Hull lead".to_owned());
        self.handoff_return = Some(HandoffReturn {
            opened: SeatViewTarget { project, seat },
            back,
            back_label: back_label.clone(),
            task,
        });
        self.open_requesting_seat(project, seat, window, cx);
        if project.is_none()
            && let Some(view) = &self.hull_conversation
        {
            view.update(cx, |view, cx| view.set_back_to(Some(back_label), cx));
        }
    }

    pub(super) fn return_from_handoff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(handoff) = self.handoff_return.take() else {
            return;
        };
        if let Some(view) = &self.hull_conversation {
            view.update(cx, |view, cx| view.set_back_to(None, cx));
        }
        let Some(view) = handoff.back else {
            self.open_hull_conversation(window, cx);
            return;
        };
        let target = view.read(cx).target();
        if let Some(project) = target.project
            && self
                .runtime_data
                .as_ref()
                .is_none_or(|data| data.project() != project)
        {
            if let Some(previous) = self.seat_view.replace(view.clone()) {
                previous.update(cx, |view, cx| view.set_active(false, cx));
            }
            self.switch_project(project, self.project_name(project, cx), false, cx);
            self.pending_inbox_seat = Some((project, target.seat));
            self.request_project_load(cx);
            return;
        }
        let Some(index) = self
            .snapshot
            .seats
            .iter()
            .position(|item| Some(item.project) == target.project && item.seat == target.seat)
        else {
            Self::show_seat_notice("That seat is no longer available.", window, cx);
            return;
        };
        if let Some(previous) = self.seat_view.replace(view.clone()) {
            previous.update(cx, |view, cx| view.set_active(false, cx));
        }
        view.update(cx, |view, cx| view.set_active(true, cx));
        self.selected_index = Some(index);
        self.set_destination(AppDestination::Seats, cx);
        self.sync_seat_view(window, cx);
        cx.notify();
    }
}

pub(super) struct HandoffReturn {
    pub(super) opened: SeatViewTarget,
    /// The sending seat's chat; `None` is the Hull chat, which the shell always keeps.
    back: Option<Entity<SeatViewEntity>>,
    back_label: String,
    /// The prompt to reveal once the recipient's chat opens.
    task: Option<hull_core::TaskId>,
}
