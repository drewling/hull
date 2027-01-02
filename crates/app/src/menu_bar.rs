//! A menu bar status item that shows whether seats are working. Its menu summarises the work by
//! project, mirrors the keep-awake setting and brings Hull forward. Rebuilt only when what it
//! shows changes.

use std::collections::BTreeMap;

use gpui::App;
use hull_core::{ProjectId, SeatId};
use objc2::{
    AnyThread as _, DefinedClass as _, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObject, NSObjectProtocol},
    sel,
};
use objc2_app_kit::{
    NSControlStateValueOn, NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem,
    NSVariableStatusItemLength,
};
use objc2_foundation::{MainThreadMarker, NSData, NSSize, NSString, ns_string};
use tokio::sync::broadcast::error::RecvError;

use crate::{
    format::truncate_seat_name,
    runtime_data::{PROJECT_SEAT_LIMIT, RuntimeHostData},
    shell::RuntimeHostGlobal,
    voice_preferences::VoicePreferences,
};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy)]
enum Choice {
    ToggleKeepAwake,
    OpenHull,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "HullMenuBarTarget"]
    #[ivars = Box<dyn Fn(Choice)>]
    struct Target;

    impl Target {
        #[unsafe(method(toggleKeepAwake:))]
        fn toggle_keep_awake(&self, _sender: &AnyObject) {
            (self.ivars())(Choice::ToggleKeepAwake);
        }

        #[unsafe(method(openHull:))]
        fn open_hull(&self, _sender: &AnyObject) {
            (self.ivars())(Choice::OpenHull);
        }
    }

    unsafe impl NSObjectProtocol for Target {}
);

/// What the menu shows. Equal snapshots need no rebuild.
#[derive(Clone, PartialEq, Eq, Default)]
struct Snapshot {
    /// Working seats per project, `None` for Hull chat.
    working: BTreeMap<Option<ProjectId>, Vec<SeatId>>,
    keep_awake: bool,
    keep_awake_error: Option<String>,
}

pub(crate) fn start(cx: &mut App) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = cx.to_async();
    let target: Retained<Target> = {
        let app = app.clone();
        let this = mtm.alloc::<Target>().set_ivars(Box::new(move |choice| {
            let app = app.clone();
            // Deferred so a click never re-enters GPUI mid-event.
            app.foreground_executor()
                .spawn({
                    let app = app.clone();
                    async move { app.update(|cx| choose(choice, cx)) }
                })
                .detach();
        }));
        // SAFETY: `NSObject::init` takes no arguments and the ivars are set.
        unsafe { msg_send![super(this), init] }
    };
    let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
    if let Some(button) = item.button(mtm) {
        let data = NSData::with_bytes(include_bytes!(
            "../../../assets/icon/Hull.icon/Assets/icon.svg"
        ));
        if let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) {
            image.setSize(NSSize::new(21., 21.));
            image.setTemplate(true);
            image.setAccessibilityDescription(Some(ns_string!("Hull")));
            button.setImage(Some(&image));
        } else {
            tracing::error!("Could not load the Hull menu bar symbol");
        }
    }
    let mut preferences = crate::keep_awake::subscribe_desktop_changes();
    cx.spawn(async move |cx| {
        let mut shown = None;
        let mut rows = BTreeMap::new();
        let mut changes = None;
        loop {
            let snapshot = cx.update(|cx| snapshot(cx));
            let data = cx.update(|cx| {
                cx.try_global::<RuntimeHostGlobal>()
                    .map(|host| host.0.data())
            });
            if let Some(data) = &data {
                changes.get_or_insert_with(|| data.subscribe_changes());
            }
            if shown.as_ref() != Some(&snapshot) {
                rows.retain(|id, _| snapshot.working.contains_key(&Some(*id)));
                if let Some(data) = &data {
                    for (&project, seats) in &snapshot.working {
                        let Some(id) = project else { continue };
                        if shown
                            .as_ref()
                            .and_then(|old: &Snapshot| old.working.get(&project))
                            != Some(seats)
                        {
                            rows.insert(id, project_rows(data, id, seats).await);
                        }
                    }
                }
                render(mtm, &item, &target, &snapshot, &rows);
                shown = Some(snapshot);
            }
            let received = tokio::select! {
                received = async {
                    match changes.as_mut() {
                        Some(changes) => changes.recv().await,
                        None => std::future::pending().await,
                    }
                } => Some(received),
                changed = preferences.changed() => {
                    if changed.is_err() { return; }
                    shown = None;
                    None
                },
            };
            match received {
                None => {}
                Some(Ok(change)) => invalidate_roster(&mut shown, change),
                Some(Err(RecvError::Lagged(_))) => shown = None,
                Some(Err(RecvError::Closed)) => return,
            }
        }
    })
    .detach();
}

// A rename changes the label without changing the working seat IDs.
fn invalidate_roster(shown: &mut Option<Snapshot>, change: hull_runtime::RuntimeChange) {
    if let hull_runtime::RuntimeChange::Data {
        project,
        decision: None,
    } = change
    {
        if let Some(id) = project {
            if let Some(seats) = shown.as_mut().and_then(|s| s.working.get_mut(&Some(id))) {
                // Keep the key so the next snapshot also differs if the last seat stops.
                seats.clear();
            }
        } else {
            *shown = None;
        }
    }
}

fn snapshot(cx: &App) -> Snapshot {
    let mut working = BTreeMap::new();
    if let Some(host) = cx.try_global::<RuntimeHostGlobal>() {
        for (project, seat) in host.0.data().runtime.working_seats() {
            working.entry(project).or_insert_with(Vec::new).push(seat);
        }
    }
    Snapshot {
        working,
        keep_awake: cx
            .try_global::<VoicePreferences>()
            .is_some_and(|preferences| preferences.keep_awake),
        keep_awake_error: cx
            .try_global::<VoicePreferences>()
            .and_then(|preferences| preferences.keep_awake_error.clone()),
    }
}

struct StatusRow {
    title: String,
    full: String,
}

async fn project_rows(
    data: &RuntimeHostData,
    project: ProjectId,
    working: &[SeatId],
) -> Vec<StatusRow> {
    let runtime = data.runtime.clone();
    let roster = data
        .run_on_executor(async move {
            runtime
                .project_roster(project, PROJECT_SEAT_LIMIT)
                .await
                .map_err(Into::into)
        })
        .await;
    let roster = match roster {
        Ok(roster) => roster,
        Err(error) => {
            tracing::warn!(%error, "menu bar could not load working seats");
            return vec![StatusRow {
                title: format!("{} working · Couldn’t load names", working.len()),
                full: error.to_string(),
            }];
        }
    };
    let seats = roster.seats.into_iter().map(|s| (s.id, s.name));
    seat_rows(&roster.project.name, working, seats)
}

fn seat_rows(
    project: &str,
    working: &[SeatId],
    seats: impl Iterator<Item = (SeatId, String)>,
) -> Vec<StatusRow> {
    let mut names: Vec<_> = seats
        .filter_map(|(id, name)| working.contains(&id).then_some(name))
        .collect();
    names.sort();
    if names.len() < working.len() {
        names.push(format!("{} names unavailable", working.len() - names.len()));
    }
    let prefix = truncate_seat_name(project, 24);
    let mut rows = Vec::new();
    let mut rest = names.as_slice();
    while let Some((first, others)) = rest.split_first() {
        let mut title = format!("{prefix} · {}", truncate_seat_name(first, 28));
        let mut count = 1;
        for name in others {
            if title.chars().count() + 2 + name.chars().count() > 55 {
                break;
            }
            title.push_str(", ");
            title.push_str(name);
            count += 1;
        }
        let (shown, remaining) = rest.split_at(count);
        rows.push(StatusRow {
            title,
            full: format!("{project} · {}", shown.join(", ")),
        });
        rest = remaining;
    }
    rows
}

fn choose(choice: Choice, cx: &mut App) {
    match choice {
        Choice::ToggleKeepAwake => {
            if cx.has_global::<VoicePreferences>() {
                let preferences = cx.global_mut::<VoicePreferences>();
                let enabled = !preferences.keep_awake;
                // A failure stays on the preference, where the menu and Settings both show it.
                drop(preferences.set_keep_awake(enabled));
            }
            // The Settings toggle reads the preference when it renders.
            cx.refresh_windows();
        }
        Choice::OpenHull => {
            cx.activate(true);
            if let Some(window) = cx.windows().into_iter().next() {
                window
                    .update(cx, |_, window, _| window.activate_window())
                    .ok();
            }
        }
    }
}

fn render(
    mtm: MainThreadMarker,
    item: &NSStatusItem,
    target: &Target,
    snapshot: &Snapshot,
    rows: &BTreeMap<ProjectId, Vec<StatusRow>>,
) {
    let total: usize = snapshot.working.values().map(Vec::len).sum();
    if let Some(button) = item.button(mtm) {
        button.setTitle(&*if total > 0 {
            NSString::from_str(&format!(" {total}"))
        } else {
            NSString::new()
        });
    }

    let menu = NSMenu::new(mtm);
    let heading = match total {
        0 => "All seats idle".to_owned(),
        1 => "1 seat working".to_owned(),
        n => format!("{n} seats working"),
    };
    let status = |title: &str| NSMenuItem::sectionHeaderWithTitle(&NSString::from_str(title), mtm);
    menu.addItem(&status(&heading));
    let mut projects: Vec<_> = snapshot.working.iter().collect();
    projects.sort_by_key(|(_, seats)| std::cmp::Reverse(seats.len()));
    for (project, _) in projects {
        let Some(id) = project else {
            menu.addItem(&status("Hull chat"));
            continue;
        };
        for row in rows.get(id).into_iter().flatten() {
            let item = status(&row.title);
            if row.title != row.full {
                item.setToolTip(Some(&NSString::from_str(&row.full)));
            }
            menu.addItem(&item);
        }
    }
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    let awake = row(
        mtm,
        "Keep Mac awake while seats work",
        sel!(toggleKeepAwake:),
        target,
    );
    if snapshot.keep_awake {
        awake.setState(NSControlStateValueOn);
    }
    menu.addItem(&awake);
    if let Some(error) = &snapshot.keep_awake_error {
        menu.addItem(&status(&format!("Couldn’t save: {error}")));
    }
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    menu.addItem(&row(mtm, "Open Hull", sel!(openHull:), target));
    item.setMenu(Some(&menu));
}

fn row(
    mtm: MainThreadMarker,
    title: &str,
    action: objc2::runtime::Sel,
    target: &Target,
) -> Retained<NSMenuItem> {
    // SAFETY: the target outlives the menu: `start` keeps it alive for the app's lifetime.
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            mtm.alloc(),
            &NSString::from_str(title),
            Some(action),
            ns_string!(""),
        )
    };
    unsafe { item.setTarget(Some(target)) };
    item
}
