//! A menu bar status item that shows whether seats are working. Its menu summarises the work by
//! project, mirrors the keep-awake setting and brings Hull forward. Rebuilt only when what it
//! shows changes.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use gpui::App;
use hull_core::ProjectId;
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
use objc2_foundation::{MainThreadMarker, NSData, NSString, ns_string};
use tokio::sync::broadcast::error::TryRecvError;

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
    // Keep the two template images without loading the system symbol catalog.
    let idle = menu_icon(include_bytes!("../assets/status/menu-idle.svg"));
    let working = menu_icon(include_bytes!("../assets/status/menu-working.svg"));
    cx.spawn(async move |cx| {
        let mut shown = None;
        let mut names = BTreeMap::new();
        let mut changes = None;
        loop {
            let snapshot = cx.update(|cx| snapshot(cx));
            // Only an unscoped change can rename a project, so seat activity never reloads names.
            let data = cx.update(|cx| {
                cx.try_global::<RuntimeHostGlobal>()
                    .map(|host| host.0.data())
            });
            if let Some(data) = &data {
                changes.get_or_insert_with(|| data.subscribe_changes());
            }
            let mut renamed = false;
            while let Some(received) = changes.as_mut().map(|receiver| receiver.try_recv()) {
                match received {
                    Ok(hull_runtime::RuntimeChange::Data {
                        project: None,
                        decision: None,
                    })
                    | Err(TryRecvError::Lagged(_)) => renamed = true,
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
            if renamed {
                names.clear();
                shown = None;
            }
            if shown.as_ref() != Some(&snapshot) {
                if snapshot
                    .working
                    .keys()
                    .flatten()
                    .any(|id| !names.contains_key(id))
                {
                    let loaded = if let Some(data) = &data {
                        project_names(data, &snapshot.working).await
                    } else {
                        Ok(BTreeMap::new())
                    };
                    match loaded {
                        Ok(loaded) => names.extend(loaded),
                        Err(error) => {
                            tracing::warn!(%error, "menu bar could not load project names");
                        }
                    }
                }
                let icon = if snapshot.working.is_empty() {
                    &idle
                } else {
                    &working
                };
                render(mtm, &item, &target, &snapshot, &names, icon.as_deref());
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
        keep_awake_error: cx
            .try_global::<VoicePreferences>()
            .and_then(|preferences| preferences.keep_awake_error.clone()),
    }
}

async fn project_names(
    data: &crate::runtime_data::RuntimeHostData,
    working: &BTreeMap<Option<ProjectId>, usize>,
) -> Result<BTreeMap<ProjectId, String>, crate::runtime_data::ProjectLoadError> {
    let wanted: BTreeSet<_> = working.keys().flatten().copied().collect();

    let mut names = BTreeMap::new();
    let mut offset = 0;
    loop {
        let page = data.load_projects(offset, PROJECT_PAGE_SIZE).await?;
        names.extend(
            page.projects
                .into_iter()
                .filter(|project| wanted.contains(&project.id))
                .map(|project| (project.id, project.name)),
        );
        if names.len() == wanted.len() {
            return Ok(names);
        }
        let Some(next_offset) = page.next_offset else {
            return Ok(names);
        };
        offset = next_offset;
    }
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

fn menu_icon(bytes: &[u8]) -> Option<Retained<NSImage>> {
    let Some(image) = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(bytes)) else {
        tracing::error!("could not load the Hull menu bar icon");
        return None;
    };
    image.setTemplate(true);
    image.setAccessibilityDescription(Some(ns_string!("Hull")));
    Some(image)
}

fn render(
    mtm: MainThreadMarker,
    item: &NSStatusItem,
    target: &Target,
    snapshot: &Snapshot,
    names: &BTreeMap<ProjectId, String>,
    icon: Option<&NSImage>,
) {
    let total: usize = snapshot.working.values().sum();
    if let Some(button) = item.button(mtm) {
        button.setImage(icon);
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
    if let Some(error) = &snapshot.keep_awake_error {
        menu.addItem(&row(
            mtm,
            &format!("Couldn’t save: {error}"),
            None,
            target,
            false,
        ));
    }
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

#[cfg(test)]
mod tests {
    use super::project_names;
    use crate::{runtime_data::RuntimeHostData, sidebar::PROJECT_PAGE_SIZE};
    use hull_core::ProjectId;
    use hull_runtime::{HostProviderRouteSettings, Runtime};
    use std::collections::BTreeMap;

    #[test]
    fn project_names_finds_an_active_project_after_the_first_page() {
        let root = tempfile::tempdir().unwrap();
        let executor = tokio::runtime::Runtime::new().unwrap();
        let active = ProjectId::new();
        crate::runtime_data::test_support::seed_project_list(
            &root,
            (0..PROJECT_PAGE_SIZE)
                .map(|index| (ProjectId::new(), format!("Project {index}")))
                .chain(std::iter::once((active, "Active project".to_owned()))),
        );
        let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
        executor.block_on(async {
            let first = runtime.list_projects(0, PROJECT_PAGE_SIZE).await.unwrap();
            let next = first.next_offset.expect("a second project page");
            let second = runtime
                .list_projects(next, PROJECT_PAGE_SIZE)
                .await
                .unwrap()
                .projects
                .into_iter()
                .next()
                .expect("second page has a project");
            assert_eq!(second.id, active);
            assert!(!first.projects.iter().any(|project| project.id == active));
        });
        let data = RuntimeHostData::for_test(
            runtime,
            executor.handle().clone(),
            HostProviderRouteSettings::default(),
        );
        let names = executor
            .block_on(project_names(&data, &BTreeMap::from([(Some(active), 1)])))
            .unwrap();

        assert_eq!(
            names.get(&active).map(String::as_str),
            Some("Active project")
        );
    }
}

#[test]
fn menu_diamonds_decode_as_accessible_templates() {
    for bytes in [
        include_bytes!("../assets/status/menu-idle.svg").as_slice(),
        include_bytes!("../assets/status/menu-working.svg").as_slice(),
    ] {
        let image = menu_icon(bytes).expect("AppKit must decode the menu bar image");
        assert!(image.isTemplate());
        assert_eq!(image.size().width, 17.);
        assert_eq!(image.size().height, 17.);
        assert_eq!(
            image.accessibilityDescription().as_deref(),
            Some(ns_string!("Hull"))
        );
    }
}
