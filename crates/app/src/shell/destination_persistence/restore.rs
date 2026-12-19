use hull_core::{CommandId, SeatViewSnapshot};

use super::{AppDestination, SavedDestination};
use crate::runtime_data::{ProjectSelection, RuntimeHostData, RuntimeProjectData};

pub(super) struct RestoredDestination {
    pub(super) saved: SavedDestination,
    pub(super) project: Option<RuntimeProjectData>,
    pub(super) seats: Option<SeatViewSnapshot>,
}

pub(super) async fn validate_destination(
    host: &RuntimeHostData,
    mut saved: SavedDestination,
) -> Result<RestoredDestination, String> {
    let project_id = match saved.destination {
        AppDestination::ProjectInbox(project) => Some(project),
        AppDestination::ProjectScope(scope) => Some(scope.project()),
        AppDestination::Seats | AppDestination::ProjectHome | AppDestination::Routines => {
            saved.project
        }
        _ => None,
    };
    let project = if let Some(project) = project_id {
        match host.runtime.project_is_archived(project).await {
            Ok(false) => {
                let roster = host
                    .runtime
                    .project_roster(project, 1)
                    .await
                    .map_err(|_| "The last screen could not be restored.".to_owned())?;
                Some((project, roster.project.name))
            }
            Ok(true) => None,
            Err(error)
                if error.store_error_kind()
                    == Some(hull_runtime::RuntimeStoreErrorKind::ProjectNotFound) =>
            {
                None
            }
            Err(_) => return Err("The last screen could not be restored.".to_owned()),
        }
    } else {
        None
    };
    let project_required = matches!(
        saved.destination,
        AppDestination::Seats
            | AppDestination::ProjectHome
            | AppDestination::ProjectScope(_)
            | AppDestination::ProjectInbox(_)
            | AppDestination::Routines
    );
    if project_required && project.is_none() {
        saved.destination = AppDestination::HullConversation;
        saved.project = None;
        saved.seat = None;
    }
    let data = project.map(|(project, name)| host.for_project(project, name));
    let seats = if let Some(data) = &data {
        Some(validate_project_screen(data, &mut saved).await?)
    } else {
        None
    };
    Ok(RestoredDestination {
        saved,
        project: data,
        seats,
    })
}

async fn validate_project_screen(
    data: &RuntimeProjectData,
    saved: &mut SavedDestination,
) -> Result<SeatViewSnapshot, String> {
    let selection = ProjectSelection::new(data.project(), CommandId::new());
    let snapshot = data
        .load_project(selection)
        .await
        .result
        .map_err(|_| "The last project could not be loaded.".to_owned())?;
    if snapshot.availability.is_err() {
        return Err("The last project could not be loaded.".to_owned());
    }
    if saved.destination == AppDestination::Seats
        && !snapshot
            .seats
            .iter()
            .any(|seat| Some(seat.seat) == saved.seat)
    {
        saved.destination = AppDestination::HullConversation;
        saved.seat = None;
    }
    if let AppDestination::ProjectScope(scope) = saved.destination {
        let home = data.load_project_home(selection).await;
        let tree = home
            .mission_tree
            .map_err(|_| "The last project could not be loaded.".to_owned())?;
        if !crate::project_home::scope_is_in_mission_snapshot(scope, &tree) {
            saved.destination = AppDestination::HullConversation;
        }
    }
    Ok(snapshot)
}
