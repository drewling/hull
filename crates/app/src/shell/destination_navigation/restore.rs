use super::*;

pub(super) async fn resolve_destination(
    host: &crate::runtime_data::RuntimeHostData,
    saved: &SavedDestination,
) -> Result<
    Option<(
        Option<super::super::RuntimeProjectData>,
        Option<hull_core::SeatViewSnapshot>,
    )>,
    String,
> {
    let mut projects = Vec::new();
    let mut offset = 0;
    loop {
        let page = host
            .load_projects(offset, 500)
            .await
            .map_err(|error| error.to_string())?;
        projects.extend(page.projects);
        let Some(next) = page.next_offset else { break };
        offset = next;
    }
    let find_project = |id| {
        projects
            .iter()
            .find(|project| project.id == id && project.archived_at.is_none())
    };
    let project = saved.project.and_then(find_project);
    let project_required = matches!(
        saved.destination,
        AppDestination::Seats
            | AppDestination::ProjectHome
            | AppDestination::ProjectScope(_)
            | AppDestination::Routines
            | AppDestination::UserModel
    );
    if project_required && project.is_none() {
        return Ok(None);
    }
    match saved.destination {
        AppDestination::ProjectInbox(id) if find_project(id).is_none() => return Ok(None),
        AppDestination::ProjectScope(scope) if saved.project != Some(scope.project()) => {
            return Ok(None);
        }
        _ => {}
    }
    let data = project.map(|project| host.for_project(project.id, project.name.clone()));
    let mut seats = None;
    if let Some(data) = &data {
        let selection = super::super::ProjectSelection::new(data.project(), CommandId::new());
        match saved.destination {
            AppDestination::Seats => {
                let snapshot = data
                    .load_project(selection)
                    .await
                    .result
                    .map_err(|error| error.to_string())?;
                if snapshot.availability != ViewAvailability::Available(()) {
                    return Err("Seat data is unavailable".to_owned());
                }
                if !snapshot
                    .seats
                    .iter()
                    .any(|seat| Some(seat.seat) == saved.seat)
                {
                    return Ok(None);
                }
                seats = Some(snapshot);
            }
            AppDestination::ProjectScope(scope) => {
                let snapshot = data
                    .load_project_home(selection)
                    .await
                    .mission_tree
                    .map_err(|error| error.to_string())?;
                if !crate::project_home::scope_is_in_mission_snapshot(scope, &snapshot) {
                    return Ok(None);
                }
            }
            _ => {}
        }
    }
    Ok(Some((data, seats)))
}
