//! Unseen replies: the sidebar's dots and the finished-work notification.

use std::collections::{HashMap, HashSet};

use hull_core::{ProjectId, SeatId, UnreadChat};

use super::*;

#[derive(Default)]
pub(super) struct UnreadState {
    pub(super) chats: Vec<UnreadChat>,
    /// Chats already reported since they became unread, and whether as failed. None until the
    /// first read, which reports nothing from before this launch.
    reported: Option<HashMap<SeatId, bool>>,
    task: Option<Task<()>>,
    queued: bool,
}

impl UnreadState {
    pub(super) fn hull(&self) -> bool {
        self.chats.iter().any(|chat| chat.project.is_none())
    }

    pub(super) fn seats(&self) -> HashSet<SeatId> {
        self.chats.iter().map(|chat| chat.seat).collect()
    }

    pub(super) fn projects(&self) -> HashSet<ProjectId> {
        self.chats.iter().filter_map(|chat| chat.project).collect()
    }
}

fn notification_tag(project: Option<ProjectId>, seat: SeatId) -> String {
    let scope = project.map_or_else(|| "host".to_owned(), |id| id.to_string());
    format!("hull-chat-{scope}-{seat}")
}

pub(super) fn parse_chat_notification_tag(tag: &str) -> Option<(Option<ProjectId>, SeatId)> {
    let ids = tag.strip_prefix("hull-chat-")?;
    let (project, seat) = match ids.strip_prefix("host-") {
        Some(seat) => (None, seat),
        None => {
            let (project, seat) = ids.split_at_checked(36)?;
            (
                Some(ProjectId::from_uuid(project.parse().ok()?)),
                seat.strip_prefix('-')?,
            )
        }
    };
    Some((project, SeatId::from_uuid(seat.parse().ok()?)))
}

impl AppShell {
    /// One read at a time with one more queued, so a busy team cannot starve it.
    pub(super) fn refresh_unread(&mut self, cx: &mut Context<Self>) {
        if self.unread.task.is_some() {
            self.unread.queued = true;
            return;
        }
        let Some(host) = self.host_runtime_data() else {
            return;
        };
        let window = self.window_handle;
        self.unread.task = Some(cx.spawn(async move |this, cx| {
            let chats = host
                .submit_project_command(|runtime| async move { runtime.unread_chats().await })
                .await;
            cx.update_window(window, |_, window, app| {
                this.update(app, |shell, cx| {
                    shell.unread.task = None;
                    match chats {
                        Ok(chats) => shell.apply_unread(chats, window, cx),
                        Err(error) => tracing::warn!(%error, "could not read unseen replies"),
                    }
                    if std::mem::take(&mut shell.unread.queued) {
                        shell.refresh_unread(cx);
                    }
                })
                .ok();
            })
            .ok();
        }));
    }

    /// Notifies once when a request finishes or fails while Hull is behind another app. An open
    /// question has its own notification, and keeps its chat from being done. While Away the
    /// briefing covers it.
    fn apply_unread(&mut self, chats: Vec<UnreadChat>, window: &Window, cx: &mut Context<Self>) {
        for old in &self.unread.chats {
            if !chats.iter().any(|chat| chat.seat == old.seat) {
                cx.dismiss_system_notification(&notification_tag(old.project, old.seat))
                    .detach();
            }
        }
        let first = self.unread.reported.is_none();
        let quiet = first || window.is_window_active() || self.away.read(cx).is_away();
        let reported = self.unread.reported.get_or_insert_default();
        reported.retain(|seat, _| chats.iter().any(|chat| chat.seat == *seat));
        for chat in chats.iter().filter(|chat| chat.done) {
            if reported.insert(chat.seat, chat.failed) == Some(chat.failed) || quiet {
                continue;
            }
            let (title, body) = if chat.failed {
                ("Hull couldn’t finish your request", "Open Hull to see why.")
            } else {
                ("Hull finished your request", "Open Hull to read the reply.")
            };
            cx.show_system_notification(gpui::SystemNotification {
                tag: notification_tag(chat.project, chat.seat).into(),
                title: title.into(),
                body: body.into(),
                actions: Vec::new(),
            });
        }
        self.unread.chats = chats;
        cx.notify();
    }

    /// The chat on screen in the front window has been seen.
    pub(super) fn see_open_chat(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !window.is_window_active() {
            return;
        }
        let Some(seat) = self
            .active_conversation_view(cx)
            .map(|view| view.read(cx).target().seat)
        else {
            return;
        };
        let Some(index) = self.unread.chats.iter().position(|chat| chat.seat == seat) else {
            return;
        };
        let Some(host) = self.host_runtime_data() else {
            return;
        };
        let chat = self.unread.chats.remove(index);
        if let Some(reported) = &mut self.unread.reported {
            reported.remove(&seat);
        }
        cx.dismiss_system_notification(&notification_tag(chat.project, seat))
            .detach();
        cx.spawn(async move |this, cx| {
            let saved = host
                .submit_project_command(
                    move |runtime| async move { runtime.mark_chat_seen(seat).await },
                )
                .await;
            if let Err(error) = saved {
                tracing::warn!(%error, "could not mark a reply as seen");
                return;
            }
            // A read already under way may still list it. The view may have closed.
            this.update(cx, |shell, cx| shell.refresh_unread(cx)).ok();
        })
        .detach();
        cx.notify();
    }
}
