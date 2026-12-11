//! A menu bar status item that shows whether seats are working. Its menu summarises the work by
//! project, mirrors the keep-awake setting and brings Hull forward. Rebuilt only when what it
//! shows changes.

use std::{collections::BTreeMap, time::Duration};

use gpui::{App, AsyncApp};
use hull_core::ProjectId;
use objc2::{
    DefinedClass as _, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObject, NSObjectProtocol},
    sel,
};
use objc2_app_kit::{
    NSControlStateValueOn, NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem,
    NSVariableStatusItemLength,
};
use objc2_foundation::{MainThreadMarker, NSString, ns_string};

use crate::{
    shell::RuntimeHostGlobal, sidebar::PROJECT_PAGE_SIZE, voice_preferences::VoicePreferences,
};

const POLL: Duration = Duration::from_secs(2);
const MAX_PROJECT_ROWS: usize = 5;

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
    working: BTreeMap<Option<ProjectId>, usize>,
    keep_awake: bool,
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
    cx.spawn(async move |cx| {
        let mut shown = None;
        let mut names = BTreeMap::new();
        loop {
            let snapshot = cx.update(|cx| snapshot(cx));
            if shown.as_ref() != Some(&snapshot) {
                if snapshot
                    .working
                    .keys()
                    .flatten()
                    .any(|id| !names.contains_key(id))
                {
                    names = project_names(&cx).await;
                }
                render(mtm, &item, &target, &snapshot, &names);
                shown = Some(snapshot);
            }
            cx.background_executor().timer(POLL).await;
        }
    })
    .detach();
}

fn snapshot(cx: &App) -> Snapshot {
    let mut working = BTreeMap::new();
    if let Some(host) = cx.try_global::<RuntimeHostGlobal>() {
        for (project, _) in host.0.data().runtime.working_seats() {
            *working.entry(project).or_default() += 1;
        }
    }
    Snapshot {
        working,
        keep_awake: cx
            .try_global::<VoicePreferences>()
            .is_some_and(|preferences| preferences.keep_awake),
    }
}

async fn project_names(cx: &AsyncApp) -> BTreeMap<ProjectId, String> {
    let Some(data) = cx.update(|cx| {
        cx.try_global::<RuntimeHostGlobal>()
            .map(|host| host.0.data())
    }) else {
        return BTreeMap::new();
    };
    match data.load_projects(0, PROJECT_PAGE_SIZE).await {
        Ok(page) => page.projects.into_iter().map(|p| (p.id, p.name)).collect(),
        Err(error) => {
            tracing::warn!(%error, "menu bar could not load project names");
            BTreeMap::new()
        }
    }
}

fn choose(choice: Choice, cx: &mut App) {
    match choice {
        Choice::ToggleKeepAwake => {
            if cx.has_global::<VoicePreferences>() {
                let preferences = cx.global_mut::<VoicePreferences>();
                let enabled = !preferences.keep_awake;
                if let Err(error) = preferences.set_keep_awake(enabled) {
                    tracing::warn!(%error, "could not save keep awake from the menu bar");
                }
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
    names: &BTreeMap<ProjectId, String>,
) {
    let total: usize = snapshot.working.values().sum();
    if let Some(button) = item.button(mtm) {
        let symbol = if total > 0 { "diamond.fill" } else { "diamond" };
        let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str(symbol),
            Some(ns_string!("Hull")),
        );
        if let Some(image) = &image {
            image.setTemplate(true);
        }
        button.setImage(image.as_deref());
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
    menu.addItem(&row(mtm, &heading, None, target, false));
    let mut projects: Vec<_> = snapshot.working.iter().collect();
    projects.sort_by_key(|(_, count)| std::cmp::Reverse(**count));
    for (project, count) in projects.iter().take(MAX_PROJECT_ROWS) {
        let name = match project {
            None => "Hull",
            Some(id) => names.get(id).map_or("Project", String::as_str),
        };
        menu.addItem(&row(
            mtm,
            &format!("{name} · {count} working"),
            None,
            target,
            false,
        ));
    }
    if projects.len() > MAX_PROJECT_ROWS {
        let more = projects.len() - MAX_PROJECT_ROWS;
        menu.addItem(&row(mtm, &format!("and {more} more"), None, target, false));
    }
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    let awake = row(
        mtm,
        "Keep Mac awake while seats work",
        Some(sel!(toggleKeepAwake:)),
        target,
        true,
    );
    if snapshot.keep_awake {
        awake.setState(NSControlStateValueOn);
    }
    menu.addItem(&awake);
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    menu.addItem(&row(mtm, "Open Hull", Some(sel!(openHull:)), target, true));
    item.setMenu(Some(&menu));
}

fn row(
    mtm: MainThreadMarker,
    title: &str,
    action: Option<objc2::runtime::Sel>,
    target: &Target,
    enabled: bool,
) -> Retained<NSMenuItem> {
    // SAFETY: the target outlives the menu: `start` keeps it alive for the app's lifetime.
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            mtm.alloc(),
            &NSString::from_str(title),
            action,
            ns_string!(""),
        )
    };
    unsafe { item.setTarget(Some(target)) };
    item.setEnabled(enabled);
    item
}
