use std::{io::Write, path::Path};

use gpui::{AppContext as _, Context, Window};

use crate::toast_stack::{Notice, ToastWindowExt as _};

use hull_core::{ProjectId, SeatId};
use serde::{Deserialize, Serialize};

use super::{AppShell, destination_navigation::AppDestination};

struct ScreenBackupToast;

mod restore;
use restore::{RestoredDestination, validate_destination};
#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct SavedDestination {
    pub(super) destination: AppDestination,
    pub(super) project: Option<ProjectId>,
    pub(super) seat: Option<SeatId>,
}

pub(super) const UNSAVED_DURING_STARTUP: &str =
    "Your last screen will not be saved until Hull finishes starting.";

pub(super) type DestinationRead =
    tokio::sync::oneshot::Receiver<Result<(Option<SavedDestination>, Option<String>), String>>;

pub(super) fn read_destination(
    root: &Path,
) -> Result<(Option<SavedDestination>, Option<String>), String> {
    let path = root.join("last-destination.json");
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok((None, None)),
        Err(_) => return Err("The last screen could not be read.".to_owned()),
    };
    match serde_json::from_slice(&bytes) {
        Ok(saved) => Ok((Some(saved), None)),
        Err(_) => {
            let backup = format!("last-destination.invalid-{}.json", uuid::Uuid::now_v7());
            std::fs::rename(path, root.join(&backup))
                .map_err(|_| "The invalid last-screen file could not be preserved.".to_owned())?;
            Ok((None, Some(backup)))
        }
    }
}

pub(super) fn write_destination(root: &Path, saved: &SavedDestination) -> Result<(), String> {
    let bytes =
        serde_json::to_vec(saved).map_err(|_| "The last screen could not be saved.".to_owned())?;
    let mut temporary = tempfile::NamedTempFile::new_in(root)
        .map_err(|_| "The last screen could not be saved.".to_owned())?;
    temporary
        .write_all(&bytes)
        .map_err(|_| "The last screen could not be saved.".to_owned())?;
    temporary
        .persist(root.join("last-destination.json"))
        .map_err(|_| "The last screen could not be saved.".to_owned())?;
    Ok(())
}

impl AppShell {
    pub(super) fn start_destination_restore(
        &mut self,
        host: crate::runtime_data::RuntimeHostData,
        cx: &mut Context<Self>,
    ) {
        if self.destination_restore_task.is_some() || self.destination_restore_finished {
            return;
        }
        let Some(read) = self.destination_read.take() else {
            self.new_work_notice = Some("The last screen could not be restored.".to_owned());
            return;
        };
        let window = self.window_handle;
        self.destination_restore_task = Some(cx.spawn(async move |this, cx| {
            let outcome = match read.await {
                Ok(Ok((Some(saved), notice))) => validate_destination(&host, saved)
                    .await
                    .map(|saved| (Some(saved), notice)),
                Ok(Ok((None, notice))) => Ok((None, notice)),
                Ok(Err(error)) => Err(error),
                Err(_) => Err("The last screen could not be restored.".to_owned()),
            };
            // A closed window no longer needs its restoration result.
            cx.update_window(window, |_, window, app| {
                this.update(app, |shell, cx| {
                    drop(shell.destination_restore_task.take());
                    shell.destination_restore_finished = true;
                    match outcome {
                        Ok((restored, backup)) => {
                            if let Some(backup) = backup {
                                window.push_toast(
                                    Notice::default()
                                        .id::<ScreenBackupToast>()
                                        .top()
                                        .message(format!("Previous screen file preserved. Hull moved the unreadable file in its data folder: {backup}"))
                                        .with_dismiss("screen-backup-dismiss"),
                                    cx,
                                );
                            }
                            if !shell.destination_restore_overridden
                                && let Some(restored) = restored
                            {
                                shell.apply_restored_destination(restored, window, cx);
                            }
                            shell.persist_current_destination();
                        }
                        Err(error) => {
                            shell.new_work_notice = Some(error);
                        }
                    }
                    cx.notify();
                })
                .ok();
            })
            .ok();
        }));
    }

    pub(super) fn start_destination_storage(
        &mut self,
        root: std::path::PathBuf,
        cx: &mut Context<Self>,
    ) {
        if self.destination_writer.is_some() {
            return;
        }
        let (sender, mut receiver) = tokio::sync::watch::channel(None::<SavedDestination>);
        let (read_sender, read_receiver) = tokio::sync::oneshot::channel();
        self.destination_writer = Some(sender);
        self.destination_read = Some(read_receiver);
        let mut writer = Some(cx.background_spawn(async move {
            let result = std::fs::create_dir_all(&root)
                .map_err(|_| "The last screen could not be read.".to_owned())
                .and_then(|()| read_destination(&root));
            let can_write = result.is_ok();
            // A closed shell may no longer need the initial read.
            if read_sender.send(result).is_err() {
                tracing::debug!("Last-screen reader closed");
            }
            if !can_write {
                return;
            }
            while receiver.changed().await.is_ok() {
                let saved = receiver.borrow_and_update().clone();
                if let Some(saved) = saved
                    && let Err(error) = write_destination(&root, &saved)
                {
                    tracing::warn!(%error, "could not persist last screen");
                }
            }
        }));
        let shell = cx.entity().downgrade();
        gpui::App::on_app_quit(cx, move |cx| {
            // A closed shell has already dropped its sender.
            shell
                .update(cx, |shell, _| {
                    shell.persist_current_destination();
                    drop(shell.destination_writer.take());
                })
                .ok();
            let writer = writer.take();
            async move {
                if let Some(writer) = writer {
                    writer.await;
                }
            }
        })
        .detach();
    }

    pub(super) fn persist_current_destination(&self) {
        if !self.destination_restore_finished && !self.destination_restore_overridden {
            return;
        }
        let Some(writer) = &self.destination_writer else {
            return;
        };
        let project = self.runtime_data.as_ref().map(|data| data.project());
        let seat = if self.destination == AppDestination::Seats {
            self.selected_index
                .and_then(|index| self.snapshot.seats.get(index))
                .map(|seat| seat.seat)
        } else {
            None
        };
        if self.destination == AppDestination::Seats && seat.is_none() {
            return;
        }
        let saved = SavedDestination {
            destination: self.destination,
            project,
            seat,
        };
        let changed = writer.borrow().as_ref() != Some(&saved);
        if changed {
            let _previous = writer.send_replace(Some(saved));
        }
    }

    fn apply_restored_destination(
        &mut self,
        restored: RestoredDestination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let RestoredDestination {
            saved,
            project,
            seats,
        } = restored;
        if let Some(data) = project {
            let name = data.project_name().to_owned();
            self.runtime_data = Some(data);
            if let Some(seats) = seats {
                self.snapshot = crate::view_model::SeatRoster::from_runtime(name, seats);
            }
            self.request_project_entry_load(cx);
        }
        match saved.destination {
            AppDestination::HullConversation => self.open_hull_conversation(window, cx),
            AppDestination::Seats => {
                self.selected_index = self
                    .snapshot
                    .seats
                    .iter()
                    .position(|seat| Some(seat.seat) == saved.seat);
                self.set_destination(AppDestination::Seats, cx);
                self.sync_seat_view(window, cx);
            }
            AppDestination::Inbox => self.enter_inbox(window, cx),
            AppDestination::ProjectInbox(project) => self.enter_project_inbox(project, window, cx),
            AppDestination::Routines => self.open_routines(window, cx),
            AppDestination::Settings => self.open_settings(window, cx),
            destination => self.set_destination(destination, cx),
        }
    }
}
