use super::ProjectRuntimeContexts;
use hull_core::ProjectId;
use hull_runtime::{HostProviderRouteSettings, Runtime};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::atomic::{AtomicBool, AtomicUsize},
};
use tokio::sync::{Notify, RwLock};

pub(crate) fn without_data_dir(
    startup_project: Option<ProjectId>,
    runtime: Runtime,
    route_settings: HostProviderRouteSettings,
) -> ProjectRuntimeContexts {
    let mut contexts = HashMap::new();
    if let Some(project) = startup_project {
        contexts.insert(
            project,
            super::ProjectRuntimeContext {
                project,
                runtime: runtime.clone(),
                route_settings: route_settings.clone(),
            },
        );
    }
    ProjectRuntimeContexts {
        data_dir: PathBuf::new(),
        startup_project,
        route_settings,
        root_runtime: runtime,
        contexts: RwLock::new(contexts),
        archived_projects: RwLock::new(HashSet::new()),
        recovery_issues: RwLock::new(HashMap::new()),
        changed: Notify::new(),
        closed: AtomicBool::new(false),
        discovery_offset: AtomicUsize::new(0),
    }
}
