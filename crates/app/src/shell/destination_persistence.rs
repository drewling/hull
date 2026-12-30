use std::{
    io::Write,
    path::{Path, PathBuf},
};

use gpui::{AppContext as _, Context, Window};

use hull_core::{ProjectId, SeatId};
use serde::{Deserialize, Serialize};
use tokio::sync::{oneshot, watch};

use crate::toast_stack::{Notice, ToastWindowExt as _};

use super::{AppShell, destination_navigation::AppDestination};

struct ScreenBackupToast;
struct ScreenPersistenceToast;

pub(super) const WRITE_ERROR: &str = "The last screen could not be saved.";

fn show_screen_persistence_error(window: &Window, cx: &mut gpui::App, message: String) {
    window.push_toast(
        Notice::error()
            .id::<ScreenPersistenceToast>()
            .message(message),
        cx,
    );
}

mod restore;
use restore::{RestoredDestination, validate_destination};
#[cfg(all(test, unix))]
mod tests;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct SavedDestination {
    pub(super) destination: AppDestination,
    pub(super) project: Option<ProjectId>,
    pub(super) seat: Option<SeatId>,
}

pub(super) const UNSAVED_DURING_STARTUP: &str =
    "Your last screen will not be saved until Hull finishes starting.";

type DestinationReadResult = Result<(Option<SavedDestination>, Option<String>), String>;
pub(super) type DestinationRead = oneshot::Receiver<DestinationReadResult>;

pub(super) fn read_destination(
    root: &Path,
) -> Result<(Option<SavedDestination>, Option<String>), String> {
    let path = root.join("last-destination.json");
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok((None, None)),
        Err(_) => return Err("The last screen could not be read.".to_owned()),
    };
    let saved = serde_json::from_slice::<serde_json::Value>(&bytes).and_then(|mut saved| {
        // Earlier versions had mission and slice pages; their project's page lists missions now.
        if saved["destination"].get("ProjectScope").is_some() {
            saved["destination"] = "ProjectHome".into();
        }
        serde_json::from_value(saved)
    });
    match saved {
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
    let bytes = serde_json::to_vec(saved).map_err(|_| WRITE_ERROR.to_owned())?;
    let mut temporary =
        tempfile::NamedTempFile::new_in(root).map_err(|_| WRITE_ERROR.to_owned())?;
    temporary
        .write_all(&bytes)
        .map_err(|_| WRITE_ERROR.to_owned())?;
    temporary
        .persist(root.join("last-destination.json"))
        .map_err(|_| WRITE_ERROR.to_owned())?;
    Ok(())
}

async fn persist_destinations(
    root: PathBuf,
    mut destinations: watch::Receiver<Option<SavedDestination>>,
    read_sender: oneshot::Sender<DestinationReadResult>,
    write_failed: watch::Sender<Option<std::sync::Arc<()>>>,
) {
    let result = std::fs::create_dir_all(&root)
        .map_err(|_| "The last screen could not be read.".to_owned())
        .and_then(|()| read_destination(&root));
    let can_write = result.is_ok();
    if read_sender.send(result).is_err() {
        tracing::debug!("Last-screen reader closed");
    }
    if !can_write {
        return;
    }
    let mut last_written = None;
    while destinations.changed().await.is_ok() {
        let saved = destinations.borrow_and_update().clone();
        let Some(saved) = saved.filter(|saved| last_written.as_ref() != Some(saved)) else {
            continue;
        };
        last_written = match write_destination(&root, &saved) {
            Ok(()) => Some(saved),
            Err(error) => {
                tracing::warn!(%error, "could not persist last screen");
                None
            }
        };
        write_failed.send_if_modified(|failure| {
            if last_written.is_none() {
                *failure = Some(std::sync::Arc::new(()));
                true
            } else {
                failure.take().is_some()
            }
        });
    }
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
        let read = self.destination_read.take();
        let window = self.window_handle;
        self.destination_restore_task = Some(cx.spawn(async move |this, cx| {
            let mut read_failed = false;
            let mut validation_failed = false;
            let outcome = match read {
                Some(read) => match read.await {
                    Ok(Ok((Some(saved), notice))) => {
                        // Project reads eventually admit tracked Store work, which must run on
                        // the host's Tokio executor rather than GPUI's task executor.
                        let validation_host = host.clone();
                        let result = host
                            .executor()
                            .spawn(
                                async move { validate_destination(&validation_host, saved).await },
                            )
                            .await
                            .map_err(|_| "The last screen could not be restored.".to_owned())
                            .and_then(std::convert::identity);
                        validation_failed = result.is_err();
                        result.map(|saved| (Some(saved), notice))
                    }
                    Ok(Ok((None, notice))) => Ok((None, notice)),
                    Ok(Err(error)) => {
                        read_failed = true;
                        Err(error)
                    }
                    Err(_) => Err("The last screen could not be restored.".to_owned()),
                },
                None => Err("The last screen could not be restored.".to_owned()),
            };
            // A closed window no longer needs its restoration result.
            cx.update_window(window, |_, window, app| {
                this.update(app, |shell, cx| {
                    drop(shell.destination_restore_task.take());
                    shell.destination_restore_finished = true;
                    match outcome {
                        Ok((restored, backup)) => {
                            if backup.is_some() {
                                window.push_toast(
                                    Notice::default()
                                        .id::<ScreenBackupToast>()
                                        .message("Previous screen saved as backup.")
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
                        Err(error) if read_failed => {
                            shell.destination_read_error =
                                Some(format!("{error} Hull will not save the current screen."));
                        }
                        Err(error) if validation_failed => {
                            if !shell.destination_restore_overridden {
                                shell.destination_restore_error = Some(format!(
                                    "{error} Open the screen you want from the sidebar."
                                ));
                            }
                        }
                        Err(error) => {
                            show_screen_persistence_error(window, cx, error);
                        }
                    }
                    // With nothing to restore the default screen is the one to show.
                    shell.sync_destination_views(window, cx);
                    cx.notify();
                })
                .ok();
            })
            .ok();
        }));
    }

    pub(super) fn start_destination_storage(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        if self.destination_writer.is_some() {
            return;
        }
        let (sender, receiver) = watch::channel(None::<SavedDestination>);
        let (read_sender, read_receiver) = oneshot::channel();
        self.destination_writer = Some(sender);
        self.destination_read = Some(read_receiver);
        let (write_failed, mut write_status) = watch::channel(None::<std::sync::Arc<()>>);
        self.destination_write_status = Some(write_status.clone());
        let window = self.window_handle;
        let status_shell = cx.entity().downgrade();
        // The quit drain waits on the writer, not on window updates.
        cx.spawn(async move |_, cx| {
            while write_status.changed().await.is_ok() {
                let failed = write_status.borrow_and_update().clone();
                if cx
                    .update_window(window, |_, _, cx| {
                        // A closed shell no longer needs the write status.
                        status_shell
                            .update(cx, |shell, cx| {
                                shell.destination_write_failed = failed;
                                cx.notify();
                            })
                            .ok();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let mut writer = Some(cx.background_spawn(persist_destinations(
            root,
            receiver,
            read_sender,
            write_failed,
        )));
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

    pub(super) fn current_saved_destination(&self) -> Option<SavedDestination> {
        if !self.destination_restore_finished && !self.destination_restore_overridden {
            return None;
        }
        let project = self.runtime_data.as_ref().map(|data| data.project());
        let seat = if self.destination == AppDestination::Seats {
            Some(
                self.selected_index
                    .and_then(|index| self.snapshot.seats.get(index))?
                    .seat,
            )
        } else {
            None
        };
        Some(SavedDestination {
            destination: self.destination,
            project,
            seat,
        })
    }

    pub(super) fn persist_current_destination(&self) {
        let (Some(writer), Some(saved)) =
            (&self.destination_writer, self.current_saved_destination())
        else {
            return;
        };
        if !writer.is_closed() {
            // A queued value may have failed to reach disk; only the writer can deduplicate.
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
