use gpui::{Context, Window};
use hull_core::{CommandId, ProjectId, ViewAvailability};

use super::{NewWorkComposer, RosterAuthority, WorkDraft, available_seat_ids};

impl NewWorkComposer {
    pub(super) fn select_project(
        &mut self,
        project: ProjectId,
        project_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        #[cfg(target_os = "macos")]
        {
            self.invalidate_voice(cx);
            self.voice_target_id = hull_core::VoiceTargetId::new();
            self.draft_revision = hull_core::DraftRevision::default();
        }
        self.data = self.data.for_project(project, project_name);
        self.status.selected_project = Some(project);
        let draft = self.drafts.entry(project).or_insert_with(|| WorkDraft {
            project: Some(project),
            ..WorkDraft::default()
        });
        self.editor.update(cx, |editor, cx| {
            editor.set_value(draft.ask.clone(), window, cx);
        });
        self.status.seats.clear();
        self.status.roster_authority = RosterAuthority::Loading;
        self.status.error = None;
        self.status.pending = None;
        self.status.seat_ready_for_pending = false;
        self.status.progress = None;
        self.submit_attempted = false;
        let data = self.data.clone();
        let selection =
            crate::shell::runtime_data::ProjectSelection::new(project, CommandId::new());
        self.status.seat_selection = Some(selection);
        self.status.submitting = false;
        self.status.selected_project = Some(project);
        Self::load_project_seats(data, selection, cx);
    }

    pub(super) fn load_projects(&mut self, cx: &mut Context<Self>) {
        let data = self.data.clone();
        cx.spawn(async move |this, cx| {
            let outcome = data.load_projects(0, super::PROJECT_PAGE_SIZE).await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(page) = outcome.result {
                    this.status.projects = page
                        .projects
                        .into_iter()
                        .filter(|project| project.archived_at.is_none())
                        .collect();
                    this.status.projects_loaded = true;
                } else {
                    this.status.error = Some(
                        "Projects could not be loaded. Reopen the composer to retry.".to_owned(),
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_project_seats(
        data: super::RuntimeProjectData,
        selection: crate::shell::runtime_data::ProjectSelection,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let outcome = data.load_project(selection).await;
            let _ = this.update(cx, |this, cx| {
                if this.status.seat_selection != Some(selection) {
                    return;
                }
                if let Ok(snapshot) = outcome.result {
                    this.status.roster_authority =
                        if matches!(snapshot.availability, ViewAvailability::Available(())) {
                            RosterAuthority::Authoritative
                        } else {
                            RosterAuthority::Unknown
                        };
                    this.status.seats = snapshot.seats;
                    if this.status.roster_authority == RosterAuthority::Authoritative
                        && let Some(requested) = this.requested_seat.take()
                        && available_seat_ids(selection.project(), &this.status.seats)
                            .contains(&requested)
                    {
                        let draft =
                            this.drafts
                                .entry(selection.project())
                                .or_insert_with(|| WorkDraft {
                                    project: Some(selection.project()),
                                    ..WorkDraft::default()
                                });
                        draft.seat = Some(requested);
                    }
                } else {
                    this.status.roster_authority = RosterAuthority::Unknown;
                    this.status.error = Some(
                        "Project seats could not be loaded. Retry after reconnecting.".to_owned(),
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn next_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.status.projects.is_empty() {
            return;
        }
        let current = self.status.selected_project;
        let index = self
            .status
            .projects
            .iter()
            .position(|item| Some(item.id) == current)
            .unwrap_or(0);
        let next = &self.status.projects[(index + 1) % self.status.projects.len()];
        self.select_project(next.id, next.name.clone(), window, cx);
    }

    pub(super) fn cycle_seat(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.status.selected_project else {
            return;
        };
        let choices = available_seat_ids(project, &self.status.seats);
        let draft = self.drafts.entry(project).or_insert_with(|| WorkDraft {
            project: Some(project),
            ..WorkDraft::default()
        });
        draft.seat = match draft.seat {
            None => choices.first().copied(),
            Some(current) => choices
                .iter()
                .position(|seat| *seat == current)
                .and_then(|index| choices.get(index + 1).copied()),
        };
        #[cfg(target_os = "macos")]
        {
            self.invalidate_voice(cx);
            self.voice_target_id = hull_core::VoiceTargetId::new();
        }
        self.status.pending = None;
        self.status.error = None;
        self.status.seat_ready_for_pending = false;
        self.status.progress = None;
        cx.notify();
    }
}
