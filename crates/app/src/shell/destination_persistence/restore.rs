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
    let mut projects = Vec::new();
    let mut offset = 0;
    loop {
        let page = host
            .load_projects(offset, 500)
            .await
            .map_err(|_| "The last screen could not be restored. Try again.".to_owned())?;
        projects.extend(page.projects);
        let Some(next) = page.next_offset else { break };
        offset = next;
    }
    let project_id = match saved.destination {
        AppDestination::ProjectInbox(project) => Some(project),
        AppDestination::ProjectScope(scope) => Some(scope.project()),
        AppDestination::Seats
        | AppDestination::ProjectHome
        | AppDestination::Routines
        | AppDestination::UserModel => saved.project,
        _ => None,
    };
    let project = project_id.and_then(|id| {
        projects
            .iter()
            .find(|item| item.id == id && item.archived_at.is_none())
    });
    let project_required = matches!(
        saved.destination,
        AppDestination::Seats
            | AppDestination::ProjectHome
            | AppDestination::ProjectScope(_)
            | AppDestination::ProjectInbox(_)
            | AppDestination::Routines
            | AppDestination::UserModel
    );
    if project_required && project.is_none() {
        saved.destination = AppDestination::HullConversation;
        saved.project = None;
        saved.seat = None;
    }
    let data = project.map(|project| host.for_project(project.id, project.name.clone()));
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
        .map_err(|_| "The last project could not be loaded. Try again.".to_owned())?;
    if snapshot.availability.is_err() {
        return Err("The last project could not be loaded. Try again.".to_owned());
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
            .map_err(|_| "The last project could not be loaded. Try again.".to_owned())?;
        if !crate::project_home::scope_is_in_mission_snapshot(scope, &tree) {
            saved.destination = AppDestination::HullConversation;
        }
    }
    Ok(snapshot)
}
